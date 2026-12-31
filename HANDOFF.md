# Devir notu (yalnızca yedek dalda)

## Güncelleme (38)
- PR 723 (ADR-0584) birleşti: main 14a02220. Bu commit'in main CI'ı sonraki birleştirmeden önce yeşil olmalı.
- PR 724 taslak: ADR-0585 (sürükle-bırak) + ADR-0586 (yazdırma). `make test` ve hedefli QEMU testleri geçti; CI bekleniyor.
- Dal `backup/sweet-darwin-print`: PR 724'ün üstünde Windows yazdırması (ADR-0587, sürüyor): `user/win/src/print.rs`, `user/winpe/src/paper.rs`, `user/ipp/src/{pages,squeeze}.rs`, `tests/windows/prints`.
- Sıradaki: `desktop-print-smoke` Windows bölümü, ADR-0587 belgesi ve yol haritası satırı, sonra macOS NSPrintOperation (aynı `Pages` ile).

## Güncelleme (37) — 2026-12-31

- PR 721 birleşti (main fbc0759a). PR 723 (ADR-0584, Swift programları) taslak; main ve PR CI'ı yeşil olunca birleştirilecek.
- **ADR-0585, pencereler arası sürükle-bırak**: `backup/sweet-darwin-drag` dalında. Çekirdek çağrıları 108/109, sıradaki boş numara 110.
  WolfFiles → Linux/Windows/macOS programı, programlar arası her yön, WolfEditor hedef.
  Doğrulanan: `desktop-drag-smoke`, linux, mac, windows, gtk, qt dumanları (1 ve 2 işlemci), terminal_window 710 test.
- Sıradaki: `make test`, 723 birleşince main üstüne taşı, taslak PR aç. Sonra: Linux yazdırma (kâğıt), gerçek Linux programları,
  Windows eksikleri (crypt32, dbghelp, iphlpapi), Swift kitaplığını yanında getiren macOS programları.

## Güncelleme (36)

- Dal `rpm` (9 commit) origin/main dc75a334 üstüne taşındı: ADR-0575 … ADR-0583. PR'a hazırlanıyor.
- ADR-0583 bitti: Hex Fiend 2.6 (değiştirilmeden) WolfOS'ta açılıyor, yazıyor, buluyor, kaydediyor, durum 0 ile bitiyor.
  Tuş basılıyken kapanan pencerenin boş dönmesi giderildi; `~/Library` panellerde gizli.
- mac dumanı 1 ve 2 işlemcide geçti (QEMU). hut 55, paper 56, tasks 58.
- Sırada: `make test`, uyarı denetimi, geniş masaüstü dumanları, taslak PR; sonra Swift temeli, NSXMLDocument,
  sürükle-bırak, daha çok gerçek uygulama (Linux: featherpad, gnome-calculator; Windows: Node boşlukları).

## Güncelleme (35)

- PR #717 birleşti (`f9065906`). Yerel dal `rpm` artık main'in üzerinde doğrusal: ADR-0575…0581, her biri bir commit.
  0581 için `make test` ve mac smoke (1 ve 2 işlemci) geçti; uyarı denetimi ve geniş masaüstü koşuları henüz yapılmadı.
- **ADR-0582 sürüyor (bu yedekte, commit'lenmemiş hâliyle):** ileti yönlendirme/NSInvocation, geri alma, iş kuyrukları, C/CF
  işlevleri, belge sınıfları, gölge ve saydam katman, adlandırılmış panolar, metinde bulma. Sınama uygulaması `tests/mac/paper` geliştirme makinesinde
  56 ile bitiyor; WolfOS içindeki pencere adımları (`use_paper`) henüz geçmedi.
- Sırada: `use_paper`, Hex Fiend 2.6'yı WolfOS'ta açmak, ADR-0582 + yol haritası, commit, main'e taşıma, yeni taslak PR.

## Güncelleme (34) — 2026-12-31, 06.50 UTC: #717 birleşti; macOS paketleri ve nib dosyaları (ADR-0580, 0581)

- **#717 main'de** (`f9065906`, ADR-0565 … 0574). Main P0 sürüyor; yeşil olmadan yeni birleştirme yapılmaz.
- `rpm` dalı (bu yedeğin kaynağı), sonraki taslak PR: 0575 … 0581.
  - 0580: macOS programlarının kendi kütüphaneleri, çerçeveleri, paketleri; mac sınaması 1 ve 2 işlemcide geçti.
  - 0581: anahtarlı arşivler, nib dosyaları, bağlar, denetleyiciler (`found/archive.rs`, `kit/{nib,bind,holders,segments}.rs`), sınama `tests/mac/hut`,
    nib üreteci `scripts/mac_nibs.py`. Geliştirme makinesinde geçti; QEMU sınaması sürüyor.
- Eksik: 0575-0581 birlikte `make test`, bütün QEMU sınamaları, uyarı denetimi; sonra PR.
- Sonra ADR-0582: NSDocument, NSOperationQueue ve Hex Fiend 2.6'nın eksik 167 adı.
- Boş: ADR 0582, sistem çağrısı 108 (donanım oturumu ADR 0600-0606 kullanıyor).


## Güncelleme (33)
- `rpm` dalı: ADR-0578 (Linux ve macOS programlarına geniş adresler) ve ADR-0579 (GTK 4, Qt 6, PDF, sürükle-bırak) kaydedildi.
- Geçen denemeler: linuxabi 90; GTK 3, GTK 4, Qt 5, Qt 6 (1 ve 2 işlemci); Linux, mac, apps ve cost ADR-0578 ile.
- Sırada: 0575–0579 birlikte tam koşu ve uyarı denetimi, sonra #717 birleşince yeni taslak PR.

## Güncelleme (32) — 2026-12-31, 05.20 UTC: WinMerge (ADR-0576), RPM (ADR-0577), geniş adresler (ADR-0578)

- **PR #717** (taslak): 0565 … 0574, dal `claude/sweet-darwin-ihya4k` = `a65e871c`. Son düzeltme maliyet sınamasındaki okuma yarışı; önceki başlıkta diğer bütün
  masaüstü sınamaları ve `compare` geçti. Dört iş yeşil olunca squash ile birleştirilir, sonra main CI beklenir.
- Yerel dal `rpm` (bu yedeğin kaynağı), #717'den sonra tek yeni PR (0575 … 0578):
  - 0576 (commit'li): MDI, yollar, OLE panosu, VARIANT, Marlett. `office.exe` ve tam Windows sınaması 32/64 bit, 1/2 işlemci geçti; WinMerge iki dosyayı karşılaştırıyor.
  - 0577 (commit'li): `.rpm` kurma, kaldırma, `/etc/ld.so.cache`. `make desktop-apps-smoke` geçti (20 Ubuntu + 6 Fedora paketi).
  - 0578 (**commit'siz**): WolfLinux/WolfDarwin geniş pencereyi kullanır (`linuxabi/src/space.rs` seyrek sayfa kaydı, `linux/src/{memory,open,load}.rs`).
    Neden: glibc'nin iş parçacığı yığını 128 MiB adres ayırır; reddedilince her istek ayrı sayfa oluyordu, GTK 4 açılmıyordu. Host sınamaları geçti, QEMU bekliyor.
- GTK 4: `scripts/linux_gtk4_{programs.py,packages.txt}` henüz depoda değil; paketler Ubuntu 24.04 `gtk-4-examples` + bağımlılıkları (71 paket).
- Eksik: `make test`, bütün QEMU sınamaları ve uyarı denetimi 0575-0578 birlikte iken; sonra GTK 4, Qt 6, sürükle-bırak, yazdırma/PDF, Node eksikleri, macOS çerçeveleri.
- Boş: ADR 0579, sistem çağrısı 108 (donanım oturumu ADR 0600-0606 kullanıyor).

## Güncelleme (31) — 2026-12-31, 04.40 UTC: PR #717, GDI+ (ADR-0575), MDI (ADR-0576)

- **PR #717** (taslak): 0565 … 0574, dal `claude/sweet-darwin-ihya4k` = `9528c5d4`. İki iş kırmızı: `desktop-programs` (GTK sınamasında tıklama yanına düşüyordu)
  ve `compare` (bir kullanılmayan `use`). Düzeltmesi `5e50666a` (yerel dal `names`, bu yedeğin geçmişinde); `build-and-boot`/`normal-boot` bitince itilecek:
  `git merge --ff-only 5e50666a && git push`. Yeşil olunca squash ile birleştirilir. main `6d35b625` yeşil.
- 0573: gerçek Windows programları (PuTTY, 7-Zip, Notepad++, Doom …). 0574: belleksiz adresler, geniş pencere (Go, Node başlıyor).
- Yerel dal `plus` (bu yedeğin kaynağı), #717'den sonra yeni PR:
  - 0575 (commit'li): `user/plus` = GDI+, çekirdek kalıbında paketli parça, çağrı `PART` (107), `user/win/src/part.rs` yükler. SumatraPDF PDF açıyor.
    Tam Windows sınaması 32/64 bit, 1/2 işlemci geçti.
  - 0576 (**commit'siz, denenmemiş**): `user/win/src/{mdi,older}.rs`, `gdi.rs` yolları, `user/winpe/src/words.rs`, sınama `tests/windows/office`. Hedef: WinMerge.
- Sonra: WinMerge ve Node'un eksikleri, RPM/Flatpak değerlendirmesi, pano/sürükle-bırak/yazdırma/PDF, GTK 4/Qt 6, macOS çerçeveleri.
- Boş: ADR 0577, sistem çağrısı 108 (donanım oturumu ADR 0600-0606 kullanıyor).

## Güncelleme (30) — 2026-12-31, 00.40 UTC: bağlantılar, AppImage, DEB, menü (ADR-0569 … 0572)

- Dal `names` = `claude/sweet-darwin-ihya4k` + 0564 … 0572, main `22a87444` ile birleşik. PR yok; hepsi tek PR olacak.
  - 0569: yabancı programlar türüne göre açılır (WolfFiles, terminal). 0570: sembolik bağlantılar, AppImage (`nvim.appimage`).
  - 0571: `.deb` kurma, yükseltme, kaldırma (`user/linuxabi/src/{package,unpack,install}.rs`, pencere `user/linux/src/install.rs`), `make desktop-apps-smoke`.
  - 0572: kurulan programlar menüde (`menu.rs`, `linux --menu AD`); terminal satırı 256 bayt, 63 sözcük.
- 0564'ün bozduğu iki host sınaması düzeltildi (`terminal_window`, `wolffs`): `make test` bir daha tam koşmadan PR açılmaz.
- Geçti: linux ve mac smoke (n9, 0570), 25 Ubuntu paketi `dpkg-deb` ile bayt bayt aynı. Sürüyor: apps smoke sonuna dek, `make test`, sonra bütün QEMU sınamaları, uyarı denetimi.
- Boş: ADR 0573, sistem çağrısı 107.

## Güncelleme (29) — 2026-12-30, 23.00 UTC: bekleme, kilitler, Qt (ADR-0565 … 0568)

- Kullanıcının yeni isteği: WolfLinux, WolfBridge, WolfDarwin üretim kalitesine; beş başlık (başarım, Linux, Windows, macOS, tek uygulama deneyimi).
- Dal `names` = `claude/sweet-darwin-ihya4k` + 0564 … 0568. Henüz PR yok; 0562-0568 tek PR olacak.
  - 0565: çağrılar yapıldıkları işlemcide yanıtlanır. GTK kayıt penceresi donması bununla çözüldü.
  - 0566: Qt 5 programları (`make desktop-qt-smoke`).
  - 0567: `REST` (106): bekleyen program saniyede 1 200 yerine ~10 çağrı yapar; `make desktop-cost-smoke` açılış, boşta CPU ve RAM sınırlarını sınar.
  - 0568: futex: kayıp uyanma, sıra, robust ve PI kilitler.
- WolfMonitor'daki %96-100 CPU, bilerek çalıştırılan sonsuz bir kabuk döngüsüydü; boşta programlar %0.
- Doğrulanan (n7 ISO): linux 1/2 işlemci. Sürüyor: kalan bütün masaüstü sınamaları, sonra `make test`, kurtarma, AP-stall, uyarı denetimi.
- Sıradaki: WolfFiles'ta çift tıklamayla ELF/EXE/Mach-O, WolfPkg/WolfStore; sonra AppImage/DEB, pano/sürükle-bırak/yazdırma/PDF, GTK 4/Qt 6.
- Boş: ADR 0569, sistem çağrısı 107.

## Güncelleme (28) — 2026-12-30, 21.15 UTC: #711 birleşti, uzun adlar (ADR-0564)

- **#711 main'de** (`3d833124`); main P0 sürüyor, yeni birleştirmeden önce yeşil olmalı. #712 (donanım oturumu) ondan önce birleşti.
- Dal `names` = `claude/sweet-darwin-ihya4k` (0562/0563, main'in üstünde) + ADR-0564: WolfFS'te 255 baytlık ad, 32 kademe; mühürlü adlar,
  LIST için geniş tampon (bayrak), kurtarma, WolfFiles, SDK'lar, üç uyumluluk sınaması. Host sınamaları geçti; ISO 0 uyarı, yığın 29 928; QEMU sınamaları sürüyor.
- **Açık hata:** `l3afpad`'in kayıt penceresi ender olarak donuyor (yük altında 10-20 açılışta bir; liste boş kalır, yazılan görünmez).
  İş parçacığı dökümü yapan geçici sürümle aranıyor. Çözülmeden `desktop-gtk-smoke` P0'a girmemeli.
- Sonra: 0562-0564 için tek PR.
- Boş: ADR 0565, sistem çağrısı 106.

## Güncelleme (27) — 2026-12-30, 20.40 UTC: main'in kırmızısı, GTK sınaması bitti

- main `08d81e4` (#710, donanım oturumu): `desktop-programs` **kırmızı**. Neden #710 değil: `tests/linux/window.c` iki `configure` üst üste gelince
  kullanımdaki numarayı yeniden kullanıyordu. Düzeltme #711'de (head `caea7830`, main ile birleşik); P0 sürüyor, `compare` yeşil.
- Yerelde, #711'in üstünde: `int3` SIGTRAP verir; `make desktop-gtk-smoke` (Makefile + p0.yml); pencere boyut değiştirince silinmez
  (`Compositor::resize_kept`). Yeni ISO ile smoke'lar yineleniyor; önceki ISO'da linux, windows, mac, session, vfs, smp, clock, soak,
  many_files, family, packages, people, slots, seal, screens, access geçti.
- Sonra: #711 yeşilse birleştir, main P0'ı doğrula, 0562/0563 için yeni PR.
- **Sıradaki iş, ADR-0564:** WolfFS adları 32 bayt ve 8 kademe; gerçek programlar takılıyor. Tasarım: tür 3 kayıt, adın devamı (`parent` = sahibin yuvası),
  mühürlü adlar için `Cipher` ek kaydı da çevirir, superblock'ta yeni bit; `model/src/vfs_path.rs`, `recovery_path_contract.rs`, `wolf_files.rs` sınırları.
- Boş: ADR 0564, sistem çağrısı 106.

## Güncelleme (26) — 2026-12-30, 19.20 UTC: GTK programları (ADR-0562, 0563)

- #711 head `9caaa3e6`: `compare`, `desktop-programs` yeşil; `normal-boot`, `build-and-boot` sürüyor. O bitmeden dala yeni commit itilmez;
  yeni commit'ler yalnızca burada (yedekte) ve yerelde.
- ADR-0562: çekirdekteki programlar LZMA ile paketli, kalıp 10,45 MB yerine 8,67 MB.
- ADR-0563: pencere 1920x1080'e dek (çağrı 104), `/proc` dosyaları, `inotify`, birimdeki yer (çağrı 105: `statfs`, `GetDiskFreeSpaceEx`, `NSFileManager`).
  Ubuntu'nun `l3afpad`i WolfOS'ta yazıyor ve GTK'nın dosya penceresiyle kaydediyor. `gtk3-widget-factory` sonsuz döngüdeydi:
  KDE çerçeve iletişim kuralında istenen kip geri söylenmeliydi; düzeltildi, QEMU'da denenecek.
- Sürüyor: `scripts/linux_gtk_programs.py` (70 sabit paket) ve `scripts/qemu_desktop_gtk_smoke.py`; Makefile ve p0.yml'ye eklenecek (`desktop-gtk-smoke`).
- Sonra: bütün masaüstü smoke'ları, #711 birleşince 0562/0563 için yeni PR.
- Boş: ADR 0564, sistem çağrısı 106.

## Güncelleme (25) — 2026-12-30, 18.00 UTC: ana oturum devralındı (dal `claude/sweet-darwin-ihya4k`, yedek `backup/sweet-darwin`)

- main `da3f34e` (#708): üç P0 denetimi yeşil. #709 (A-01) head `964b86d1`: üçü de yeşil, birleştirilmedi (tarayıcı oturumunun payı).
- **#711** (taslak): WolfDarwin pencereleri (ADR-0560) ve makineyle büyüyen program belleği (ADR-0561). İlk koşuda `normal-boot` düştü:
  `Desk::open` 34 KB yığın istiyordu (olay kuyruğu 128); kuyruk 64 oldu, 29,9 KB. Yerelde geçti: masaüstü, saat, smp, vfs, mac, linux, windows 64/32.
- `backup/vigilant-curie`'deki `cocoa` AppKit'i ayrıca yazmıştı; birleştirme. Eksikler taşındı (çapalar, dizin kümeleri, `shared_ptr` sayaçları).
  Kalan küçük farklar: `NSBitmapImageRep` nokta mesajları, sütun taşıma bildirimleri.
- Dikkat: çekirdek kalıbı 10 450 568 bayt, üst sınır 10 485 760; büyük bir ekleme önce yer açmalı.
- Sırada: #711 yeşil, birleştirme, main P0; Paket B, C, D'nin kalanı, E, F.
- Boş: ADR 0562, sistem çağrısı 104.

## Güncelleme (24) — 2026-12-30: WolfDarwin pencereleri (ADR-0560) sürüyor

- main `da3f34e` (#708 birleşti); main P0 `52785437916` sürüyor, yeşil olmadan yeni birleştirme yok. #709 başka oturumundur, dokunulmadı.
- Dal `cocoa` = `9394d85`: C++ iş parçacıkları/kilitler/`shared_ptr`, olmayan sınıflar, `NSTableView` ve sütun/satır/hücre görünümleri, `NSBitmapImageRep`, aralıklı `NSIndexSet`.
- WolfOS içinde çalışan libui alpha4.1 örnekleri: timer, histogram, controlgallery, drawtext, datetime, cpp-multithread, test (menüler, bütün sayfalar, tablo).
- Sırada: tabloda düzenleme/kaydırma, dosya/renk/yazı panellerinin değer döndürmesi, GLFW programı; ADR-0560 metni, yol haritası satırı, `qemu_desktop_mac_smoke.py` sınamaları, tam kapılar, PR.
- Boş: ADR 0561, sistem çağrısı 103.

## Güncelleme (23) — 2026-12-30, 15.50 UTC

- **main** `99e1e2f` (#707); P0'ı `52770944848` sürüyor. **#708** head `7d82a19`: warning audit başarılı, P0 `52771850769` sürüyor. İkisi yeşil olmadan merge yok.
- **#709** (`claude/browser-css-calc-crash`, `bdd793f`) başka bir oturumun: WolfBrowser'da CSS `calc()` yığını tüketiyordu. Dokunulmadı; `user/page/src/style.rs` değişiyor.
- **Dal `cocoa`** (ADR-0560, #708'in üstünde): CoreGraphics, CoreText, Wayland istemcisi ve AppKit yazıldı, **hepsi 0 hata, 0 uyarıyla derleniyor**. WolfOS içinde henüz denenmedi.
- Sırada: libui'nin `timer`, `histogram`, `controlgallery` programları ve bir GLFW denemesi (yalnızca WolfOS içinde çalıştırılır), ADR-0560 metni, yol haritası satırı, ADR-0544 sınırları, mac smoke'a testler, tam kapılar, PR.
- Boş: ADR 0561, sistem çağrısı 103.

## Güncelleme 2026-12-30 (22) — PR 707 main'de, WolfDarwin'de Objective-C çalışıyor

- PR 707 (0557 + 0558) birleşti: main `99e1e2f`. PR P0 `52757976214` ve uyarı denetimi yeşil, 0 uyarı. Main P0 `52770944848` sürüyor.
- Dal `cocoa` `222fca8` (`script` üstünde): Objective-C çalışma ortamı, bloklar, istisnalar, `dispatch`, Foundation
  (`user/darwin/src/{objc,block,dispatch}.rs`, `found/`); `tests/mac/objects.m` iki yolla derlenip WolfOS'ta geçti (`objects`, `counted`).
  Saf sandık `user/cocoa`: yollar, boyama, yerleşim çözücüsü; 15 sınama. Henüz kullanılmayan işlevler için uyarılar AppKit ile kapanacak.
- Sırada: `script` için `make test` (koşuyor) ve 0559 PR'ı; 0560'ın yazı tipleri, CoreGraphics, CoreText, AppKit, Wayland istemcisi.
- Boş: ADR 0561, sistem çağrısı 103.

## Güncelleme 2026-12-30 (21) — ağ sınamaları geçti, WolfDarwin pencereleri (0560) başladı

- `script` `17d9bf9`: sayfanın kendi geçmişi (`pushState`), kendiliğinden indirme reddi, `e1000e-desktop` uyarısı düzeldi.
- Kesme düzeltmesi `36c22f8` QEMU'da: tarayıcı, betik, mağaza, yük ve HTTPS sınamaları geçti, `BELL_SILENT` satırı yok.
- PR 707 (`cdea4a4`) P0 `52757976214`: `build-and-boot` ve `desktop-programs` yeşil, `normal-boot` sürüyor.
- Dal `cocoa` (`script` üstünde): 0560, macOS programları için pencereler. Plan: Objective-C çalışma ortamı
  `user/darwin/src/objc.rs`; saf çizim ve yerleşim `user/cocoa`; Foundation ve AppKit, Wayland istemcisi olarak.
  Hedef: libui alpha4.1'in yayımladığı `timer`, `histogram`, `controlgallery` (yalnız WolfOS içinde çalıştırılır).
- Sırada: `script` için `make test` ve yeni betik sınaması; PR 707 merge ve main P0; 0559 PR'ı; 0560.
- Boş: ADR 0561, sistem çağrısı 103.

## Güncelleme 2026-12-30 (20) — WolfBrowser betikleri (0559) çalışıyor

- PR 706 main'de (`9747bf7`), main P0 `52752078641` yeşil. PR 707 (0557 + 0558) açık, baş `cdea4a4`, P0 `52757976214` sürüyor,
  uyarı denetimi `52757976192` yeşil. Önceki koşudaki `normal-boot` kırmızısı mühürleme sınamasındaki yarıştı (disk 192 MiB oldu).
- Dal `script` `36c22f8` (`wayland` üstünde): 0559. Motor `user/script`, sayfa tarafı `user/page/src/page.js` ve `scripts.rs`,
  tarayıcı `user/browse/src/live.rs`. Betikler kişi site için izin verene dek (Ctrl+J, `js`) kapalı; liste `data/browse/scripts`.
  `scripts/browser_scripts_smoke.py` baştan sona, eski `browser_desktop_smoke.py` de geçti (`744c429` ISO'su).
- Aynı dalda: ağ kesmesinin yanlışlıkla "güvenilmez" sayılması düzeldi (`model/src/device_bell.rs`); QEMU'da henüz denenmedi.
- `entry!(main, SAYFA)` programın yığınını belirler; tarayıcı 128 sayfa kullanır.
- Sırada: `script`te `make test` ve ağ sınamaları; PR 707 merge ve main P0; sonra 0559 PR'ı.
- Boş: ADR 0560, sistem çağrısı 103.

## Güncelleme 2026-12-30 (19) — WolfLinux pencereleri (0558) bitti

- Dal `wayland` `6cf837b` (`pieces` üstünde): Wayland sunucusu `user/linuxabi/src/wayland/`, pencere `user/linux/src/desk.rs`,
  paylaşılan bellek `user/linux/src/shared.rs`. Linux masaüstü sınaması 1 ve 2 işlemcide geçti (`window` 45, yayımlanmış
  `simple-shm` 0); normal ISO uyarısız. Elle: weston'un on istemcisi daha (Cairo/Pango ile) açılıp 0 ile bitti.
- `make test` bu SHA'da koşuyor.
- PR 706 (`376b0a5`): uyarı denetimi yeşil, P0 `52740255771` sürüyor.
- Sırada: PR 706 merge ve main P0; sonra 0557 ile 0558 tek PR.
- Boş: ADR 0559, sistem çağrısı 103.

## Güncelleme 2026-12-30 (18) — 64 parça (0557) bitti, WolfLinux pencereleri başladı

- `pieces` dalı bitti: wolffs 102 sınama, depolama, çok dosya ve 4 dakikalık soak (yeni "büyük dosyalar" bölümüyle) geçti.
- PR 706 (`376b0a5`) P0 `52740255771` ve uyarı denetimi sürüyor.
- Yazılıyor (dal `wayland`, `pieces` üstünde): ADR-0558, WolfLinux içinde küçük Wayland sunucusu: memfd, paylaşılan
  eşlemeler, SCM_RIGHTS, saf protokol `user/linuxabi/src/wayland.rs`, pencereler WolfOS penceresi.
- Sırada: PR 706 merge ve main P0; sonra 0557 PR'ı.
- Boş: ADR 0559, sistem çağrısı 103.

## Güncelleme 2026-12-30 (17) — WolfFS veri hatası düzeltildi; 64 parça (0557) yazılıyor

- main'de (0535'ten beri) ciddi hata: 1 MiB'tan büyük, parça parça yazılan dosya komşu dosyanın bloklarına taşabiliyordu
  (`wolffs_parts.rs` `free_from`). PR 706'nın son commit'i düzeltir; iki yeni sınama eski kodda kırmızıdır.
- Yerel dal `pieces` (yedek dalda da var, `git merge` ile): 0557, dosyalar 64 parçaya kadar. PR 706'dan sonra ayrı PR.
- Sırada: PR 706 tam P0 ve uyarı denetimi, merge, main P0.
- Boş: ADR 0558, sistem çağrısı 103.

## Güncelleme 2026-12-30 (16) — WolfTerminal'de arama (0556)

- `pe32` `5023c88`: 0556, Ctrl+Shift+F ile eski ve görünen satırlarda arama (`kernel/src/terminal.rs` `find`, çubuk
  `terminal_window.rs` `paint_finding`, `model/src/paint.rs` `enter_part`). Kenardaki yer işareti büyük harflerde de doğru.
- Geçenler: Windows masaüstü (1/2 işlemci × 64/32 bit) ve ses sınamaları `05c1146`'da; `make test` `05c1146`'da uyarısız;
  terminal_window 144; normal ISO uyarısız; yığın ve boş veri denetimleri. Koşan: `make test` ve sensör sınaması `5023c88`'de.
- PR 706'nın `defee09` koşusunda `build-and-boot` yeşil, `desktop-programs` kırmızı (düzeltmesi bu dalda).
- Sırada: PR 706'ya tek itiş, tam P0 ve uyarı denetimi, merge, main P0.
- Boş: ADR 0557, sistem çağrısı 103.

## Güncelleme 2026-12-30 (15) — WASAPI ve DirectSound (0555)

- `pe32` üstünde 0555: Windows programları WASAPI ve DirectSound ile de çalar; ses sınaması 64 ve 32 bitte örnek örnek geçti
  (SDL2 üç yolun her biriyle). `make test` `8431b48` için uyarısız geçti.
- `qemu_desktop_screens_smoke.py`: makine beklenen satırı yazıp hemen kapanınca sınama yanlışlıkla kırmızı oluyordu, düzeldi.
- Sırada: Windows masaüstü sınaması yeni kodla, sonra PR 706'ya tek itiş (0554, 0555, CI düzeltmesi), tam P0 ve uyarı denetimi.
- Boş: ADR 0556, sistem çağrısı 103.

## Güncelleme 2026-12-30 (14) — PR 706, Bluetooth sayfası (0554)

- PR 706'nın ilk CI'ında (`defee09`) `desktop-programs` kırmızıydı: `win typed`, 2 işlemci. Kök neden: ebeveyn çocuğunu beklerken
  terminal satır kipindeydi, o sırada basılan yukarı ok kayboluyordu. `46aa2a8` ile düzeldi (satır için yazılıp okunmayan tuşlar tuş
  kipine geçince olduğu gibi verilir). Eski ISO erken basılan tuşlarla takılıyor, yenisi geçiyor.
- Dal `pe32` `8431b48`: 0554, WolfMonitor'de Bluetooth sayfası ve WolfSettings satırı; aygıt sayfalarında fare.
  Bluetooth sınaması tamamen geçti. PR 706'ya eklenecek.
- Sırada: `make test`, oturum ve erişilebilirlik sınamaları, PR'a gönderme, tam P0 ve uyarı denetimi, merge, main P0.
- Boş: ADR 0555, sistem çağrısı 103.

## Güncelleme 2026-12-30 (13) — programlar için pano (0553)

- Dal `pe32` `defee09`: 0553. Program panoyu yalnızca kişi kendi penceresinde yapıştırınca okur, yalnızca kişi orada bir şey yapınca
  yazar (`model/src/clipboard.rs`; sistem çağrıları 101 CLIP_SET, 102 CLIP_GET). C ve Rust SDK, WolfBridge, WolfBrowser (sayfada
  fareyle seçme) ve WolfTerminal (çıktıda fareyle seçme, Ctrl+C) kullanır.
- Bu dalın getirdiği ve main'den kalan ana makine sınaması uyarıları dar cfg'lerle giderildi.
- Geçenler: model 991, terminal_window 142, sayfa 41, C SDK, tarayıcı sınaması. tam Windows (`defee09`, dört tür).
  `make test` `2152fbf`'de uyarısız geçti. Shift+Home'un Windows alanına "[1;" yazması düzeltildi.
- PR 706 açık (0545, 0547–0553), head `defee09`. Sırada: tam P0 ve uyarı denetimi, merge, main P0.
- Sonraki paket: aygıt yöneticisi penceresi, Bluetooth ayar sayfası, Wi-Fi/WPA3.
- Boş: ADR 0554, sistem çağrısı 103.

## Güncelleme 2026-12-30 (12) — main yeşil, WolfBrowser sekme ve çerez (0552)

- main `730b22e`'nin kendi P0'ı `52708565038` tamamen yeşil: yeni PR açılabilir.
- Dal `pe32` `74024db`: 0551 bitti (`calc -` dahil), 0552 WolfBrowser'da 16'ya kadar sekme ve yalnızca kendi sitesine giden, pencereyle
  silinen çerezler. Çerez kavanozu `user/web/src/cookies.rs`, site tablosu `suffixes.bin` (`scripts/build_public_suffixes.py`), sekmeler
  `user/wolfbrowser/tabs.rs`.
- Geçenler: `make test` (`d80ae3a`), tam Windows (1/2 işlemci × 32/64 bit), Mac, Linux; 0552 ile tarayıcı sınaması.
  Koşan: oturum, konfor, protected-desktop, soak.
- Sırada: bunlar geçince PR (0545, 0547–0552), tam P0 ve uyarı denetimi, merge, main P0.
- Sonraki paket: programlar için pano (WolfBrowser'da metin seçme, WolfBridge/WolfLinux panosu), aygıt yöneticisi penceresi, Bluetooth ayar sayfası.
- Boş: ADR 0553, sistem çağrısı 101.

## Güncelleme 2026-12-30 (11) — programlar WolfTerminal'de yazılanı okur (0551)

- Dal `pe32` `d80ae3a`: 0551 çekirdek, SDK'lar, `calc -`, WolfLinux, WolfDarwin ve WolfBridge konsolu.
  Sistem çağrıları 98 TERM_READ, 99 TERM_MODE, 100 TERM_WRITE.
- Tek başına geçti: `linux typed`, `linux sh`, `win typed`, `win32 typed`. Tam Windows, Mac ve Linux sınamaları koşuyor.
- `891da6d` yerel kapısı: test, windows, linux, mac, usb-network, bluetooth, hibernate, measured-start, stop, e1000e, disk yeşil.
  Kırmızılar düzeltildi: oturum (`1ea4830`), soak (dosyaları tek tek siler; 20 dakikada 117 tur, 1287 program, bellek ve disk aynı) ve
  protected-desktop'ın AMD örneği (0548'in çerçeve sayıları). Yeni head'de kapı yeniden koşmalı.
- main'in P0'ı `52708565038` sürüyor.
- Sırada: yeni head'de `make test` ve kapı, PR (0545, 0547–0551), tam P0 ve uyarı denetimi; sonra donanım/uygulama/güvenlik kalemleri.
- Boş: ADR 0552, sistem çağrısı 101.

## Güncelleme 2026-12-30 (10) — 705 main'de, WolfTerminal'de eski satırlar

- PR 705 merge edildi: main `730b22e`. main'in P0'ı `52708565038` sürüyor; yeşil olmadan yeni merge yok.
- Dal `pe32` `8eeade2`: 0545, 0547, 0548, 0549, 0550. Hepsi yeni PR'a girecek.
- 0550: WolfTerminal'den çıkan satırlar tutulur (Shift+Page/Home/End, tekerlek), `clear` ve oturum kapatma siler. `terminal.rs::Past`.
  Konfor sınaması ve oturum sınaması geçti.
- Yerel kapı `891da6d`: `make test`, windows, linux, mac yeşil; `desktop-session-smoke` kırmızıydı, çünkü 0547'nin `mem` satırı kesin
  olay listesinde yoktu. `1ea4830` ile beklenti eklendi, sınama geçti. Kapının kalanı koşuyor.
- Sırada: main P0, yeni PR, sonra donanım/uygulama/güvenlik kalemleri.
- Boş: ADR 0551, sistem çağrısı 98.

## Güncelleme 2026-12-30 (9) — PE32 devri, soak, USB ağı

- main `d2bf5bb`: kendi P0'ı (52687604957) tamamen yeşil.
- PR 705 head `246dd58` (0544 + 0546): uyarı denetimi yeşil, P0 `52696049857` sürüyor. Yeşil olunca merge edilir, sonra main'in P0'ı.
- Yerel dal `pe32` (705'in üstünde, bu yedekte): 0545 PE32, `win`/`win32` devri, `.exe` ve ilk baytlarına göre Linux/macOS programı
  açan WolfFiles; 0547 soak (P0'da üçüncü iş `desktop-programs`); 0548 USB ağları (`1e508c4`).
- 0547: 20 dakikada 113 tur, 1243 program; bellek ve disk aynı kaldı.
- 0548: ECM, NCM, RNDIS. Model `model/src/usb_net.rs`, çekirdek `usb_host/network.rs`, yönlendirme `net_route.rs`.
  `make desktop-usb-network-smoke` dört bölümüyle geçti. Fiziksel aygıt denenmedi. Diğer USB sınamaları koşuyor.
- Windows (1/2 işlemci × 32/64 bit), Linux, macOS sınamaları `c8efcce`e kadar geçti. `pe32` üzerinde tam `make test` ve P0 koşmadı.
- Diğer USB sınamaları (usb, camera, bluetooth, usb-sound, touchpad, protected-desktop) 0548 ile geçti.
- 0549 kalıcı Bluetooth: `model/src/bond_seal.rs`, `kernel/src/bond_keys.rs`; anahtar parolanın özel yarısından gelir. Yeniden başlatma
  sınaması geçti (`qemu_desktop_bluetooth_smoke.py` son bölümü).
- Deneme kolaylığı: `scripts/usbredir_network_device.py` yazılım telefonu ve adaptörüdür, çerçeveleri UDP ile QEMU'nun ağına gider.
- Sırada: 705 merge, pe32'nin yerel kapısı, yeni PR; sonra donanım, uygulama ve güvenlik kalemleri.
- Boş: ADR 0550, sistem çağrısı 98.

## Güncelleme 2026-12-30 (8) — 32 bitlik Windows, PR 705'te kurulum hatası

- PR 704 merge edildi (main `d2bf5bb`). main'in kendi P0'ı sürüyor, henüz doğrulanmadı.
- PR 705 (0544, head `dab1e04`): `normal-boot` düştü. Neden gerçek: çekirdek, kurulu diskteki 10 MiB'lık yerini aştı, `disk install`
  reddediliyor. Çözüm 0546: gömülü programlar derlemede paketlenir (`build/pack.rs`), ilk kullanımda açılır (`model/src/packed.rs`).
- 0545: `win32`, PE32 programları çalıştırır (yerel dal `pe32`, `22421a7`). `make desktop-windows-smoke` 32 ve 64 bit, 1 ve 2 işlemcide geçti.
  Ses ve ağ sınamaları iki genişliğe uyarlandı, 32 bitte henüz koşmadı. Tam `make test` ve P0 bu commit'te koşmadı.
- Deneme kolaylığı: kütüphanedeki Windows yapılarının boyutu `as_large!` ile derlemede denetlenir.
- Sırada: 0546'yı PR 705'e ekle, 705'i merge et, sonra 0545 için PR; ardından donanım ve güvenlik kalemleri.
- Boş: ADR 0547, sistem çağrısı 98.

## Güncelleme 2026-12-30 (7) — WolfDarwin, PR 704

- PR 704 (0534..0543) açık; head `05db429`. P0 ve uyarı denetimi bu head'de koşuyor. Yeşil olunca merge, sonra main'in P0'ı doğrulanır.
- `05db429`: beklemesiz `connect` artık hep `EINPROGRESS` der. `linux_net_smoke.py` bu yüzden iki koşudan birinde düşüyordu
  (7de0a3f kapısı da buradan düştü); düzeltmeden sonra art arda 8 koşu temiz.
- 7de0a3f yerel kapısı: protected-desktop, desktop-linux, test geçti; e1000e yukarıdaki hatadan düştü; desktop-session, desktop-stop sürüyor.
- `f808143`: 0544 WolfDarwin. `mac PROGRAM`: `user/linux` ikinci kez bağlanır, içinde `user/darwin` (dyld + libSystem, Rust). Saf kısım
  `user/macho` (13 test). `make desktop-mac-smoke` 1 ve 2 işlemcide geçti: kendi `check`'imiz ve macOS için yayımlanmış rg, fd, jq.
  Tam `make test` ve P0 bu commit'te koşmadı. P0'a `clang lld` paketleri ve yeni adım eklendi.
- `59ca1c1`: WolfDarwin'de istisnalar (C++ ve Rust panikleri), std::string/cout, getopt, pselect; macOS'un Ninja'sı WolfOS'ta bir proje
  derliyor, Rust'ın kendi macOS kitaplığıyla `kit` geçiyor. `desktop-mac-smoke` 1 ve 2 işlemcide geçti; macho 19 test. P0'a
  `x86_64-apple-darwin` hedefi eklendi. Tam `make test` bu commit'te koşmadı.
- `105965b`: WolfDarwin'de soketler, `kqueue`, `getaddrinfo`. `net` 1 ve 2 işlemcide ve `scripts/mac_net_smoke.py` ile ağ üzerinden geçti;
  değişen `linux_net_smoke.py` ve Linux sınaması da yeniden geçti. Yerel kapı (test, desktop-mac, e1000e, desktop-windows) sürüyor.
- Deneme kolaylığı: `user/darwin` sıradan bir Linux programıdır; kendi derlediğimiz Mach-O'lar bu makinede de denenebilir.
  İndirilmiş programlar yalnızca WolfOS içinde çalıştırılır.
- Sırada: PR 704'ün merge'i, 0544 için yeni PR; sonra donanım ve güvenlik kalemleri.
- Boş: ADR 0545, sistem çağrısı 98.

## Güncelleme 2026-12-30 (6) — WolfLinux'ta soketler

- `7de0a3f`: 0543. Akış, datagram ve Unix soketleri, epoll, timerfd, C kütüphanesinin kendi ad araması. Ağ yalnızca kişinin izniyle.
- Düzeltilen iki gerçek yarış (0542): kopya süreç ilk adımında saat tuzağına denk gelirse sonsuza dek dönüyordu; SIGCHLD, ebeveyn çocuğu
  topladıktan sonra gelebiliyordu. Önce 8-25 koşuda bir takılıyordu, şimdi 2 x 60 koşu temiz.
- `5be86e1`: Türkçe sözlükte iki kez duran "Locked" (ac21e98'in `make test`'i bu yüzden düşmüştü).
- Geçenler: Linux sınaması art arda 4 kez (1 ve 2 işlemci), `linux_net_smoke.py` (e1000e), linuxabi 28 test.
- 5be86e1 kapısı: test, desktop-linux, desktop-windows geçti; protected-desktop yan yük altında ses parçası bölündüğü için düştü, sakin makinede
  yeniden koşmalı; desktop-session, desktop-stop, e1000e sürüyor. Hepsi geçince 0534'ten itibaren PR.
- Boş: ADR 0544, sistem çağrısı 98.

## Güncelleme 2026-12-30 (5) — WolfLinux'ta süreçler

- `638683f`: 0542. `fork/vfork/clone/wait/kill`, süreçler arası boru, ortak dosya konumu ve sırası. Çekirdekte yalnızca `SHM_GRANT` pid 0
  (aile izni). Düzeltilen gerçek hata: kopya süreç dosyayı ebeveynin eski boyutuyla okuyor, öncekinin yazdığını siliyordu.
- Geçenler: `qemu_desktop_linux_smoke.py` 1 ve 2 işlemci (family 106 soru, dash betiği, make ve Ninja ile as+ld derlemesi),
  `qemu_desktop_windows_smoke.py` 1 ve 2 işlemci, linuxabi 25, shared_memory 15, user_heap 10 test. Tam `make test` ve P0 bu commit'te koşmadı.
- ac21e98 yerel kapısı: protected-desktop, desktop-session, desktop-hibernate, measured-start, e1000e, desktop-stop, desktop-windows geçti;
  sleep, disk, offline, devices, wolfaudio, usb-sound ve `make test` sürüyor. Geçerse 0534..0540 için PR.
- Uyarı: kapı `$S/mt/out/windows`'u yeniden üretir; elle koşulan Windows sınaması kendi kopyasını kullansın.
- Sırada: WolfLinux soketleri ve epoll (ADR 0543).
- Boş: ADR 0543, sistem çağrısı 98.

## Güncelleme 2026-12-30 (4) — WolfLinux

- `b0f357a`: 0541 WolfLinux, ilk aşama. `user/linuxabi` (saf, 16 test), `user/linux` (program), çekirdekte `FS_BASE` (97) ve yükleyici programlar
  için 4 MiB'tan başlayan alçak pencere (`user_heap::Low`). `make desktop-linux-smoke` 1 ve 2 işlemcide geçti (check, dcheck/glibc, rg, fd, jq);
  `qemu_desktop_windows_smoke.py` de bu ağaçta geçti. Tam `make test` bu commit'te henüz koşmadı.
- ac21e98'de yerel kapı sürüyor (protected-desktop geçti); geçerse 0534..0540 için PR açılır.
- Sırada: WolfLinux ikinci aşama: fork/exec/wait, süreçler arası boru, soketler, epoll.
- Boş: ADR 0542, sistem çağrısı 98.

## Güncelleme 2026-12-30 (3) — ses gerilemesi, ölçülü açılış, WolfStart'ın yazması

- Main `6587f2c` P0 koşusu 52640573414 yeşil. Yerel `wolfbridge` `ac21e98` (hepsi yedekte): 0534..0540.
- Ses gerilemesi iki commit'ten geliyordu, ikisi de düzeltildi: 0534'ten beri her kopya bit bit ikinci bir CRC sayıyordu (`ff72cf9`),
  0535'ten beri her ad araması 16384 yuvanın hepsini geziyordu (`26be686`). `protected_desktop_load_smoke.py` artık ilk denemede geçiyor.
- 0539 ölçülü açılış: `vault set start`; kanıt `scripts/measured_start_smoke.py` (OVMF + swtpm, `make measured-start-smoke`, P0'da yeni adım,
  `ovmf` paketi). WolfSettings'te parola, yedek anahtar, TPM, dosyalar ve kendi kilitlenme satırları.
- 0540: WolfStart denemeleri NVMe ve SATA diske de yazıyor. Önce eski IDE kapısı olmayan makinede güncelleme hiç başlamıyordu.
  `model/src/start_disk.rs`, `start/src/controllers.rs`; kanıt `qemu_desktop_install_smoke.py`.
- 26be686'da geçen yerel kapı: protected-desktop, e1000e. Oturum sınaması bir betik yarışından düştü (düzeltildi); uyku sınamasında
  bir ses parçası yan yük altında bölündü, sakin makinede üç kez geçti.
- ac21e98'de tam yerel kapı koşuyor; geçerse yeni PR (0534..0540) açılır.
- Sırada: WolfLinux (ADR 0541). `syscall` buyruğu WolfOS'ta #UD verir, program bunu `TRAPS` ile kendisi karşılayabilir (ADR-0514).
- Boş: ADR 0541, sistem çağrısı 97.

## Güncelleme 2026-12-30 (2) — WolfBrowser

- Yerel `wolfbridge` `8683a8e`: 0538 WolfBrowser (`user/page` motor, `user/browse` program, `scripts/browser_desktop_smoke.py`
  protected-desktop'ta geçti; wolfos-page 37, wolfos-web 13 test). Ayrıca `6807e8c`: WolfFiles'ın tabloları çekirdek dosyasında yer kaplamıyor
  (0535'in getirdiği 2,4 MB'ı yerel kapı yakaladı) ve `e1000e_desktop_smoke.py` 0536'nın hemen verilen reddini biliyor.
- fdd7de9/6807e8c yerel kapısı: `make test`, wolfaudio, usb-sound geçti. protected-desktop (ses kaydında kayıp) ve oturum (saat, 47 s > 46 s) düştü;
  o sırada makinede derleme vardı. 8683a8e'de üçü makine boşken yeniden koşuyor.
- Boş: ADR 0539, sistem çağrısı 97.

## Güncelleme 2026-12-30 — sorular, güvenilen yayıncılar, WolfStore

- PR #703 (0524..0533) yeşil P0 ve uyarı denetimiyle birleşti: main `6587f2c`. Main P0 koşusu 52640573414 izleniyor;
  bitmeden yeni birleştirme yok.
- Yerel `wolfbridge` = bu yedek (`fdd7de9`, main içinde): 0534 şifreli dosyalar, 0535 WolfFS'te 16384 kayıt,
  0536 programların soruları (çağrı 96) ve kişinin seçtiği yayıncılar, 0537 WolfStore (`user/store`, `user/web/src/catalog.rs`).
- Geçenler: wolfos-web 7+, terminal_window 137, desktop_shell 73, wolfpkg 12, `qemu_desktop_questions_smoke.py`,
  `store_desktop_smoke.py` (protected-desktop). fdd7de9'da tam yerel sınama koşuyor (`make test` ve 12 masaüstü hedefi).
- Boş: ADR 0538, sistem çağrısı 97.
- Sırada: yerel sınama geçince yeni PR; ölçülü önyükleme (PCR), WolfBrowser, WolfSettings'te kasa/kişi, donanım, uzun süreli kararlılık;
  WolfBridge'de PE32, D3DCompile, DirectSound/WASAPI, WolfDX hızı.

## Güncelleme 2026-12-29 (son) — WolfVault, TPM ve çökme kaydı

- PR #702 (ADR-0514..0523) yeşil P0 ve uyarı denetimiyle birleşti: main `4370cc6`. Main P0 koşusu 52596004144 yeşil bitti.
- Yalnızca bu yedekte (sonraki PR'a girecek):
  - 0524 parola (Argon2id, X25519), kilit ekranı, mühürlü uyku görüntüsü; parolası olan masaüstü kilitli başlar
  - 0525 anahtarın bir parçası TPM'de (`vault set tpm`; tpm-crb ve tpm-tis, swtpm ile QEMU'da)
  - 0531 kullanıcı hesapları: `people add|remove|name`, `signout`; kişinin kökü `people/AD/` (WolfFS yol çözümünde),
    kapıda kişi seçimi, ilk girişte parola; `scripts/qemu_desktop_people_smoke.py` geçti
  - 0530 `media`: WAV/FLAC/MP3 çalar (kendi okuyucuları), QEMU ses kaydıyla sınandı
  - 0529 `view`: döndürme, aynalama, kırpma, ışık, kopya kaydı (PNG/JPEG), klasör ve gösteri
  - 0528 kurtarma anahtarı (`vault recovery`)
  - 0527 WolfCalc kipleri (bilimsel, programcı, birim, grafik)
  - 0526 çekirdek durunca son günlük bellekte kalır, `logs/last-stop.txt` olur; makine en çok iki kez kendi başlar
- Sınamalar: ae0473f'te `make test` 0 hata, uyku sınamasının `tpm` ve `passphrase` parçaları; sonra `desktop-stop-smoke`
  (IOMMU'lu ve IOMMU'suz) ve `qemu_desktop_calc_smoke.py` geçti. 0794c07'de `make test` ve erişilebilirlik sınaması geçti.
  Sonra e1000e/nvme/ahci/wolfaudio-desktop yapılarının derlenmesi düzeltildi; 13 yapı derleniyor. Kurulum, oturum, uyku,
  uyku görüntüsü ve protected sınamaları koşuyor; geçerse yeni PR (ADR-0524..0527) açılır.
- `desktop` yığın çerçevesi 32040'tan 18472 bayta indi. normal, qemu-tpm-tis, qemu-tpm-crb 0 uyarı.
- 88d2368 (0524..0531) üzerinde paketin tam yerel sınaması baştan koşuyor; geçerse PR açılır.
- 0532 programlar için her boyda dosya (20 MiB QEMU'da), 0533 masaüstünün dili (`language en|tr`): ikisi de bitti.
- PR #703 açık: `claude/vigilant-curie-djd7ef` = 35a8ea4 (0524..0533, main `4370cc6` üzerinde). 4e38621'in P0'ında `normal-boot`
  düştü: ses sınamasında yarış vardı (kısma tuşları ilk sesten önce okunuyordu), sınama 35a8ea4'te düzeltildi. Uyarı denetimi yeşildi.
  Tam yerel sınama 4e38621'de koşuyor. Uyku görüntüsü ve durma sınamaları P0'da `build-and-boot` işine taşındı.
- Yalnızca yerelde ve bu yedekte (#703 birleşmeden PR dalına itme): 0534 şifreli dosyalar (`vault files on|off`), 81e6e16; 0535 WolfFS'te 16384 kayıt (sayfalı dizin, `wolffs_pages.rs`), eed1f67. 0535 için ana makine WolfFS/WolfFiles testleri, 12 bin dosyalı QEMU sınaması, depolama ve şifreleme sınamaları geçti; tam `make test` ve oturum kapısı daha çalışmadı.
  Sınamalar: wolffs 93, wolf_files 150, terminal_window 132, `qemu_desktop_seal_smoke.py`, `qemu_desktop_people_smoke.py`.
- Boş: ADR 0536, sistem çağrısı 96.
- Sırada: PR'ın birleşmesi ve main P0; ölçülü önyükleme (PCR), WolfStore, donanım, 1024'ten çok dosya;
  WolfBridge'de PE32, D3DCompile, DirectSound/WASAPI, WolfDX hızı.

## Güncelleme 2026-12-29 (gece) — WolfDX ve SDL

- PR #702 (`claude/vigilant-curie-djd7ef`) açık. İki P0 koşusu kırmızı bitti, ikisinin de nedeni bulundu:
  52565939510: `build-and-boot` işinde Windows hedefi kurulu değildi (düzeltildi, 9f3347d);
  52576577442: https sınaması rastlantıya bağlıydı (bit, anlamsız sürüm baytına denk geldi; sınama düzeltildi).
- Yerel `wolfbridge` dalında, PR'a girecekler: 0521 winmm, 0522 WolfDX (Direct3D 11, düzey 10_0, yazılımla çizer;
  `user/wolfdx` + `user/win/src/dx`; programlar artık 1022 sayfa), 0523 yayımlanmış SDL2.dll.
- Geçenler: Windows sınaması 1 ve 2 işlemcide (solid.exe, play.exe, SDL2 dahil), ses sınaması (SDL'in sesi de), 32 wolfdx testi.
- Sonraki boş numaralar: ADR 0524, sistem çağrısı 96.
- Sırada: PR #702'nin birleşmesi ve main P0; sonra uyku görüntüsü anahtarı (WolfVault: TPM ya da parola), donanım, uygulama,
  güvenlik paketleri; WolfBridge'de PE32, D3DCompile, DirectSound/WASAPI, WolfDX'in hızı ve WolfGPU yolu.

## Güncelleme 2026-12-29 (akşam) — tek etkin oturum, WolfBridge

- PR #696, #699, #700, #701 birleşti. main `9ab99a3`, P0'ı yeşil (koşu 52542056527).
- Diğer oturumun yerel WolfBridge kaynağı hiçbir yerde bulunamadı (dal yok, makine bağlı değil). Yeniden yazıldı.
- Yerel dal `wolfbridge` = PR dalı `claude/vigilant-curie-djd7ef`:
  - 0514 yürütülebilir sayfalar, 0515 PE64 yükleyici ve Win32/NT, 0516 dosya tarihleri, 0517 pencere/yazı tipi çağrıları
  - 0518 pencereli programlar (gui.exe ve yayımlanmış Notepad2), 0519 Winsock (net.exe), 0520 C++ istisnaları (throw.exe, 7-Zip 24.09)
- Sınamalar: `make test` 0 hata (943f929); masaüstü listesinin 31 sınaması (d3a3b51); Windows sınaması 1 ve 2 işlemcide (60c78fb);
  e1000e-desktop, https ve windows_net (943f929). Uyarı: normal, nvme/ahci/protected/e1000e-desktop 0.
- `user/win` = sistem kitaplıkları, `user/winpe` = konakta sınanan kısım. Programın çağırdığı ama olmayan işlev programı adını söyleyerek bitirir;
  sahte başarı yok.
- Sırada: winmm (ses) -> PE32 -> WolfDX/Direct3D; WolfLinux, WolfDarwin; uyku görüntüsü için anahtar yönetimi (TPM ya da parola);
  sonra donanım, uygulama ve güvenlik paketleri (kullanıcının 6. isteği).
- İndirilen TinyCC kaynağını kapta derlemek izin denetiminde reddedildi; başka yoldan denenmedi.

## Güncelleme 2026-12-29 — masaüstü, görüntüleme ve erişilebilirlik paketi

Kullanıcı isteği: sanal masaüstü, WolfFont, tasarım, çözünürlük/DPI, erişilebilirlik, WolfAudio ve ekran
okuyucu maddelerinin hepsi bitmeden PR/P0 AÇMA. Sonunda tam sınama, PR, birleştirme, main CI ve dil
başına satır raporu.

Bitenler (host testleri geçti, `claude/vigilant-curie-djd7ef`): 0497 masaüstü ekleme/silme/adlandırma ve ekran
başına masaüstü; 0498 pencere yerleşiminin geri gelmesi; 0499 bildirim paneli ve hızlı ayarlar; 0500 yavaş ve
sıçrayan tuşlar, imleç rengi, renk filtreleri, bildirim uyarıları; 0501 hareket çerçevesi ve kapatma; 0502 başlatıcıda arama.
0496'ya kadar tam QEMU listesi geçti. 0501'e kadar dört sürüm 0 uyarı, yığın 30680/32768.

0503 harf kenarlarında alt piksel; 0504 pencere/başlatıcı tasarımı; 0505 programlara tema bilgisi (EV_LOOK) ve
bildirim çağrısı (37); yeni `qemu_desktop_comfort_smoke.py`. 0505 imajında session, comfort, pictures geçti.

PR #700 birleşti: main `49625b5`. PR'da P0 ve uyarı denetimi yeşildi; main P0 da yeşil (2026-12-29).
Sıradaki: paket 6/7'den kalanlar. Boş ADR: 0506. PR #698 0485-0490 ve 89-92 çağrılarını kullanıyor; önce o girerse main'i al.
(Aşağıdaki notlar daha eskidir.)

## Güncelleme 2026-12-28 (3) — depolama paketi

- PR #694 (`18e38e2`, ADR-0468..0472) P0'da. O bitene kadar yeni depolama commit'leri yalnızca bu yedekte; PR dalına GÖNDERME.
- **ADR-0480 bitti**: beklemeyen NVMe/AHCI/IDE sürücüleri, 4+4 paralel komut, FUA, denetleyici yeniden başlatma. Model 19/19, QEMU nvme/ahci/slow/protected/install geçti. Tam `make test` paket sonunda.
- **ADR-0481 bitti**: dosya okumaları masaüstünü bekletmiyor (yavaş diskte 1,8 s okuma, en çok 19 ms bekletme).
- **ADR-0482 ve 0476 yazıldı** (dürüst kayıt durumu, SYNC çağrısı, `disk eject`, çökme sonrası otomatik denetim, yük sınaması). PR 694 main'e birleşti (f583448). Kalan: dört sürümün sınamaları, önce/sonra ölçümü, `make test`, yeni PR.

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

## Durum (son)

- PR 694 (ADR-0468..0472) birleşti: main `f583448`, main P0 yeşil.
- Depolama paketi "Asenkron Disk I/O ve Veri Güvenliği" kod olarak bitti: ADR-0480
  (aynı anda birden çok komut, FUA, iptal, zaman aşımı), ADR-0481 (okuma masaüstünü
  tutmaz), ADR-0482 (kaydedildi = diskte; SYS_SYNC 88; eject), ADR-0483 (kesinti
  sonrası denetim, diskin payı, dizinler, kapatma kilidi düzeltmesi).
- Dört imaj 0 uyarı; en büyük yığın çerçevesi 32424 / 32768 bayt (`desktop`).
- Sıradaki: PR, P0 + uyarı denetimi, birleştirme, main CI doğrulaması.

## Önceki oturumdan kurtarılamayanlar

Uzakta commit yok, yeniden yapılacak: normal önyüklemede USB girişi, depolama
ve hub; hot-plug kurtarma; USB tekerleği; AMD-Vi ile VT-d ortak aygıt oturumu;
AMD-Vi arkasında disk, Ethernet, ses ve USB; USB sesin masaüstüne bağlanması;
HDA ile USB kulaklık arasında geçiş; dokunmatik yüzey; HID kuyruğu düzeltmesi.
Alt+Shift+Tab düzeltmesi ADR-0468'de yeniden yapıldı.

## Sıradaki işler

1. PR 696 (depolama, ADR-0480..0483) birleşti: main `b6fa00b`. Main P0 koşusu 52428989910 YEŞİL.
2. PR 698 (`claude/sweet-darwin-ihya4k`, başka oturum): dokunmatik ekran, USB kamera, WolfPower
   profilleri, işlemci hızı (ADR-0485..0488). O işleri yapma, o dala dokunma.
3. Benim paketim (paket 6, masaüstü), dal `claude/vigilant-curie-djd7ef`:
   - ADR-0489 bitti (`3aa41ee`): WolfFiles çöp kutusu, klasör kopyalama, alt klasörlerde arama,
     `trash` komutu. Host testleri ve QEMU masaüstü oturumu geçti; `make test` ve öteki sürümler paket sonunda.
   - ADR-0490 bitti (`1141408`): dört sanal masaüstü. Host testleri ve QEMU geçti.
   - ADR-0491 bitti (`136d553`): fare WolfFiles, WolfEditor, WolfSettings ve WolfMonitor içinde çalışıyor.
     Host testleri ve QEMU (PS/2 fareyle taşıma, çift tık) geçti.
   - ADR-0492 bitti (`00c2f5b`): WolfFiles'ta çoklu seçim, toplu silme/taşıma/kopyalama/geri alma.
   - ADR-0493 bitti: pencereler yarım ve çeyrek ekran (tuşlar, fareyle kenara taşıma).
   - Paket birleşti: PR 699, main `62d1d89`. Main P0 koşusu 52448915637 YEŞİL.
   - Yeni paket: ADR-0494 bitti (WolfFiles sekmeleri; host ve QEMU vfs testi geçti). ADR-0495 bitti (görev görünümü; host ve QEMU vfs testi geçti). ADR-0496 bitti (açık tema; host ve QEMU writing testi geçti). Sıradaki: paket kapanışı (make test, dört sürüm, bütün QEMU testleri, PR).

Boş ADR numarası: 0497. Boş sistem çağrısı: main'de 89, ama PR 698 kamera için dört numara alıyor.
QEMU kanıtı fiziksel donanım desteği değildir.
