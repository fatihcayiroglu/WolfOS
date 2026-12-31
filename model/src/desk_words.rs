//! The desktop's own words in the language somebody chose (ADR-0533). English
//! is written where it is used, and is the key to the others here: what has
//! no translation stays as it is. Names, numbers and what programs write are
//! never looked up. No allocation, no devices.

use crate::speech::Language;
use crate::unicode_text::text_width;

const SPACES: [u8; 32] = [b' '; 32];

/// `word` in `language`, or itself.
pub fn own(word: &str, language: Language) -> &str {
    match language {
        Language::English => word,
        Language::Turkish => TURKISH.iter().find(|(english, _)| *english == word).map_or(word, |(_, turkish)| turkish),
    }
}

/// `text` in `language` with the spaces, line ends and escape sequences
/// around it, in three pieces. Two spaces or more after it make a column,
/// which stays where it is as far as there is room.
pub fn parts(text: &[u8], language: Language) -> [&[u8]; 3] {
    let whole = [&b""[..], text, b""];
    if language == Language::English {
        return whole;
    }
    let (mut from, mut to) = (0, text.len());
    while let Some(&b) = text[from..].first() {
        from += match b {
            b' ' | b'\r' | b'\n' => 1,
            0x1b => match text[from..].iter().skip(2).position(|b| (0x40..0x7f).contains(b)) {
                Some(end) => end + 3,
                None => return whole,
            },
            _ => break,
        };
    }
    while to > from && matches!(text[to - 1], b' ' | b'\r' | b'\n') {
        to -= 1;
    }
    let Ok(word) = core::str::from_utf8(&text[from..to]) else { return whole };
    let other = own(word, language);
    let tail = &text[to..];
    let column = tail.len() > 1 && tail.iter().all(|&b| b == b' ');
    let tail = match (text_width(word) + tail.len()).checked_sub(text_width(other)) {
        Some(room) if column => &SPACES[..room.clamp(1, SPACES.len())],
        None if column => &SPACES[..1],
        _ => tail,
    };
    [&text[..from], other.as_bytes(), tail]
}

/// The cells `text` takes in `language`, where nothing in it moves the cursor.
pub fn width(text: &[u8], language: Language) -> usize {
    parts(text, language).into_iter().map(|part| core::str::from_utf8(part).map_or(0, text_width)).sum()
}

/// Write `text` in `language`, as `parts` has it.
pub fn say(text: &[u8], language: Language, out: &mut dyn FnMut(&[u8])) {
    for part in parts(text, language) {
        if !part.is_empty() {
            out(part);
        }
    }
}

/// The words, English first; none of those twice.
const TURKISH: &[(&str, &str)] = &[
    // The screen reader.
    ("list", "liste"), ("label", "etiket"), ("group", "grup"), ("menu", "menü"), ("text", "metin"), ("buttons", "düğmeler"), ("button", "düğme"), ("program", "program"),
    ("nothing chosen", "seçili öğe yok"), ("edit", "düzenleme"), ("item", "öğe"), ("heading", "başlık"), ("check box", "onay kutusu"),
    ("slider", "kaydırıcı"), ("password", "parola"), ("picture", "resim"), ("on", "açık"), ("off", "kapalı"), ("not available", "kullanılamaz"),
    ("Taskbar", "Görev çubuğu"), ("Wolf menu", "Wolf menüsü"), ("Task view", "Görev görünümü"), ("Notices", "Bildirimler"), ("windows", "pencereler"), ("no windows", "pencere yok"), ("Desktop", "Masaüstü"), ("closed", "kapalı"), ("minimised", "küçültülmüş"), ("on another desktop", "başka masaüstünde"),
    // The locked screen.
    ("Seconds until the next try", "Yeni denemeye kalan saniye"), ("Caps Lock is on", "Caps Lock açık"),
    ("Up and Down choose who you are", "Yukarı ve Aşağı oklarıyla kim olduğunuzu seçin"),
    ("Choose a passphrase", "Bir parola seçin"),
    ("Your recovery key", "Kurtarma anahtarınız"),
    ("The same once more", "Aynısını bir daha yazın"),
    ("Locked", "Kilitli"),
    ("This machine hibernated", "Bu makine oturumu diske kaydetti"),
    ("The passphrase there is now", "Şimdiki parola"),
    ("One moment", "Bir saniye"),
    ("That is not the passphrase", "Parola bu değil"),
    ("It takes 8 characters or more", "En az 8 karakter gerekli"),
    ("They were not the same. Once more from the beginning", "İkisi aynı değildi. Baştan bir daha"),
    ("Esc again starts without it: what was open is lost", "Bir daha Esc onsuz başlatır: açık olanlar kaybolur"),
    ("8 characters or more. If it is forgotten nobody can open what it locks", "En az 8 karakter. Unutulursa kilitlediğini kimse açamaz"),
    ("Enter keeps it, Esc leaves everything as it was", "Enter kaydeder, Esc her şeyi olduğu gibi bırakır"),
    ("Type the passphrase, then Enter", "Parolayı yazıp Enter'a basın"),
    ("Type the passphrase or the recovery key, then Enter", "Parolayı ya da kurtarma anahtarını yazıp Enter'a basın"),
    ("Write it down and keep it away from this machine: it opens what the passphrase opens, and is not shown again. Enter ends", "Yazıp bu makineden uzakta saklayın: parolanın açtığını açar ve bir daha gösterilmez. Enter bitirir"),
    ("Its passphrase, then Enter, goes on with it. Esc starts without it", "Parolası ve Enter oturumu sürdürür. Esc onsuz başlatır"),
    ("Enter goes on, Esc leaves everything as it was", "Enter sürdürür, Esc her şeyi olduğu gibi bırakır"),
    ("open", "açık"), ("blank", "boş"), ("deleted", "silindi"), ("hidden", "gizli"), ("capital", "büyük"), ("end of line", "satır sonu"),
    ("space", "boşluk"), ("full stop", "nokta"), ("comma", "virgül"), ("colon", "iki nokta"), ("semicolon", "noktalı virgül"),
    ("exclamation mark", "ünlem"), ("question mark", "soru işareti"), ("apostrophe", "kesme"), ("quotation mark", "tırnak"),
    ("hyphen", "tire"), ("underscore", "alt çizgi"), ("slash", "bölü"), ("backslash", "ters bölü"), ("bar", "dik çizgi"),
    ("opening bracket", "parantez aç"), ("closing bracket", "parantez kapat"), ("opening square bracket", "köşeli parantez aç"),
    ("closing square bracket", "köşeli parantez kapat"), ("opening brace", "süslü parantez aç"), ("closing brace", "süslü parantez kapat"),
    ("less than", "küçüktür"), ("greater than", "büyüktür"), ("equals", "eşittir"), ("plus", "artı"), ("asterisk", "yıldız"),
    ("ampersand", "ve işareti"), ("percent", "yüzde"), ("number sign", "kare"), ("at sign", "et işareti"), ("tilde", "tilde"),
    // The desktop.
    ("desktop", "masaüstü"),
    (", screen", ", ekran"),
    ("is new", "yeni"),
    ("is its name", "artık adı bu"),
    ("is gone, its windows are beside it", "kapandı, pencereleri yanındakinde"),
    ("there can't be more desktops", "daha fazla masaüstü olamaz"),
    ("one desktop stays", "bir masaüstü hep kalır"),
    ("a desktop's name has no room for more", "masaüstü adında daha fazla yer yok"),
    ("(minimised)", "(küçültülmüş)"),
    ("WolfOS was cut off:", "WolfOS yarıda kaldı:"),
    ("files checked, all whole", "dosya denetlendi, hepsi sağlam"),
    ("files are damaged. disk check names them", "dosya bozuk. disk check adlarını söyler"),
    ("the files could not be checked", "dosyalar denetlenemedi"),
    ("The screen did not take that size", "Ekran o boyutu almadı"),
    ("A screen is too narrow to stand like that", "Ekran öyle durmak için çok dar"),
    ("The screen has its size from before again", "Ekran önceki boyutuna döndü"),
    ("Find:", "Bul:"),
    ("not there", "yok"),
    ("Not copied: it is longer than the clipboard.", "Kopyalanmadı: panodan uzun."),
    ("The screens stand as before again", "Ekranlar yine eskisi gibi duruyor"),
    ("writing your files to the disk first", "önce dosyalarınız diske yazılıyor"),
    ("the disk failed: the last changes are lost if you leave. Ask again to leave", "disk bozuldu: çıkarsanız son değişiklikler kaybolur. Çıkmak için bir daha isteyin"),
    ("the update did not start: this is the version before it", "güncelleme başlamadı: bu, ondan önceki sürüm"),
    ("No passphrase to lock with: `vault set` in WolfTerminal chooses one", "Kilitlemek için parola yok: WolfTerminal'de `vault set` bir tane seçer"),
    ("Your files are sealed: only your passphrase opens them", "Dosyalarınız mühürlendi: yalnız parolanız açar"),
    ("Your files are open: whoever has the disk reads them", "Dosyalarınız açık: diski alan okur"),
    ("Some files are as they were: `vault files` says how many", "Bazı dosyalar olduğu gibi kaldı: `vault files` kaç tane olduğunu söyler"),
    ("The disk stopped the work on your files; it goes on at the next start", "Disk, dosyalarınızdaki işi durdurdu; sonraki açılışta sürer"),
    ("Your files stay sealed: the file with their key is gone or damaged", "Dosyalarınız mühürlü kaldı: anahtar dosyası yok ya da bozuk"),
    ("There is no passphrase any more", "Artık parola yok"),
    ("The passphrase is set", "Parola ayarlandı"),
    ("The passphrase is set, and the old recovery key is void: `vault recovery` makes one", "Parola ayarlandı, eski kurtarma anahtarı geçersiz: `vault recovery` yenisini yapar"),
    ("The screen reader is off: access reader on", "Ekran okuyucu kapalı: access reader on"),
    ("layout", "klavye"),
    ("cpus", "işlemci"),
    ("free", "boş"),
    ("MiB  display", "MiB  ekran"),
    ("battery", "pil"),
    ("% charging", "% doluyor"),
    ("camera: PID", "kamera: PID"),
    ("Notice", "Bildirim"),
    ("Screens", "Ekranlar"),
    ("as asked", "istendiği gibi"),
    (": Enter keeps it, Esc goes back. Back by itself in", ": Enter kalsın, Esc geri alsın. Kendiliğinden dönüş:"),
    ("Alt-Tab switches windows, drag a title bar to move one, Wolf or Left GUI opens the launcher", "Alt-Tab pencere değiştirir, başlık çubuğu taşır, Wolf ya da sol GUI başlatıcıyı açar"),
    ("Quick settings", "Hızlı ayarlar"),
    ("There are none", "Hiç yok"),
    (", new:", ", yeni:"),
    ("Clear all", "Hepsini sil"),
    // What a program asks (ADR-0536).
    ("Question", "Soru"), ("a question for you", "size bir sorusu var"), ("may it use the network?", "ağı kullanabilir mi?"), ("may other computers call it?", "başka bilgisayarlar ona ulaşabilir mi?"),
    ("may it hear the microphone?", "mikrofonu dinleyebilir mi?"), ("may it see through the camera?", "kamerayı kullanabilir mi?"),
    ("may it install a program?", "bir program kurabilir mi?"), ("may it upgrade a program?", "bir programı yükseltebilir mi?"),
    ("may it remove a program?", "bir programı kaldırabilir mi?"), ("It can reach any computer until it ends.", "Kapanana dek her bilgisayara ulaşabilir."),
    ("Computers of your network can reach it until it ends.", "Ağınızdaki bilgisayarlar kapanana dek ona ulaşabilir."),
    ("Until it ends. The status bar shows when it does.", "Kapanana dek. Kullandığında durum çubuğu gösterir."),
    ("Only allow it if you started it for that.", "Yalnızca bunun için başlattıysanız izin verin."),
    ("What it saved stays.", "Kaydettikleri kalır."), ("From", "Yayıncı:"), (", whom you trust.", ", güveniyorsunuz."),
    ("It may use nothing but a folder of its own.", "Kendi klasöründen başka bir şey kullanamaz."), ("It may", "İzni:"),
    ("read your files", "dosyalarınızı okumak"), ("use the network, if you allow it then", "o sırada izin verirseniz ağı kullanmak"),
    ("hear the microphone, if you allow it then", "o sırada izin verirseniz mikrofon"),
    ("use the camera, if you allow it then", "o sırada izin verirseniz kamera"),
    ("Install", "Kur"), ("Don't install", "Kurma"), ("Keep", "Kalsın"), ("Remove", "Kaldır"), ("Allow", "İzin ver"), ("Don't allow", "İzin verme"),
    ("Super+Y: answer with the keyboard", "Super+Y: klavyeyle yanıtla"),
    ("Left and Right choose, Enter answers, Escape later", "Sol/sağ seçer, Enter yanıtlar, Escape sonraya bırakır"),
    // The launcher.
    ("type to find", "yazarak bul"),
    ("nothing found", "bir şey bulunamadı"),
    ("Sign out", "Oturumu kapat"),
    ("Restart", "Yeniden başlat"),
    ("Power off", "Kapat"),
    // WolfSettings.
    ("Language", "Dil"),
    ("more", "tane daha"),
    ("Refresh rate: the screen's own", "Yenileme hızı: ekranın kendisininki"),
    ("Audio:", "Ses:"),
    ("no admitted device", "izinli aygıt yok"),
    ("Mic consent: WolfTerminal mic command", "Mikrofon izni: WolfTerminal'de mic"),
    ("Up/Down choose, Left/Right change", "Yukarı/Aşağı seç, Sol/Sağ değiştir"),
    ("Keyboard layout", "Klavye düzeni"),
    ("GUI+Space layout", "GUI+Boşluk düzen"),
    ("Pointer speed", "İmleç hızı"),
    ("Output volume", "Ses düzeyi"),
    ("Output mute", "Ses kapalı"),
    ("Interface scale", "Arayüz ölçeği"),
    ("Second scale", "İkinci ölçek"),
    ("Screen turned", "Ekran dönüşü"),
    ("Second turned", "İkinci dönüşü"),
    ("degrees", "derece"),
    ("Second's place", "İkincinin yeri"),
    ("Bars and menu on screen", "Çubuklar ve menü ekranı"),
    ("Desktops", "Masaüstleri"),
    ("Each screen's", "Her ekranın kendi"),
    ("All screens", "Bütün ekranlar"),
    ("Windows at start", "Açılışta pencere"),
    ("As left", "Bırakıldığı gibi"),
    ("As ever", "Her zamanki gibi"),
    ("Do not disturb", "Rahatsız etme"),
    ("Text size", "Yazı boyu"),
    ("Colours", "Renkler"),
    ("Light", "Açık renk"),
    ("Dark", "Koyu renk"),
    ("Accent colour", "Vurgu rengi"),
    ("Amber", "Kehribar"),
    ("Frost", "Ayaz"),
    ("Pine", "Çam"),
    ("Dusk", "Alacakaranlık"),
    ("Berry", "Böğürtlen"),
    ("Stone", "Taş"),
    ("Effects", "Efektler"),
    ("Shadows and glass", "Gölge ve saydamlık"),
    ("None, for speed", "Yok, hız için"),
    ("High contrast", "Yüksek karşıtlık"),
    ("Sticky keys", "Yapışkan tuşlar"),
    ("Pointer size", "İmleç boyu"),
    ("Slow keys", "Yavaş tuşlar"),
    ("Bounce keys", "Sıçrayan tuşlar"),
    ("Pointer colour", "İmleç rengi"),
    ("Colour filter", "Renk filtresi"),
    ("For red-blind eyes", "Kırmızı körlüğü için"),
    ("For green-blind eyes", "Yeşil körlüğü için"),
    ("For blue-blind eyes", "Mavi körlüğü için"),
    ("Greys only", "Yalnız griler"),
    ("Motion", "Hareket"),
    ("Letter edges", "Harf kenarları"),
    ("Whole pixels", "Tam piksel"),
    ("Stripes, red first", "Şerit, önce kırmızı"),
    ("Stripes, blue first", "Şerit, önce mavi"),
    ("Notices also", "Bildirimler de"),
    ("Nothing", "Bir şey yapma"),
    ("Light up the edge", "Kenarı yaksın"),
    ("Make a sound", "Ses çıkarsın"),
    ("Light up and sound", "Işık ve ses"),
    ("Magnifier", "Büyüteç"),
    ("Magnifier shape", "Büyüteç biçimi"),
    ("screen", "ekran"),
    ("lens", "mercek"),
    ("strip", "şerit"),
    ("Reader voice", "Okuyucu dili"),
    ("Voice speed", "Konuşma hızı"),
    ("Voice volume", "Konuşma sesi"),
    ("Screen reader", "Ekran okuyucu"),
    ("Mouse keys", "Fare tuşları"),
    ("Screen keyboard", "Ekran klavyesi"),
    ("By touch", "Dokununca"),
    ("Network", "Ağ"),
    ("On", "Açık"),
    ("Off", "Kapalı"),
    ("None", "Yok"),
    ("Auto", "Kendiliğinden"),
    ("Auto (", "Kendi ("),
    ("(fixed)", "(sabit)"),
    ("On (no device)", "Açık (aygıt yok)"),
    ("On (no cable)", "Açık (kablo yok)"),
    ("On (no address)", "Açık (adres yok)"),
    ("On (connected)", "Açık (bağlı)"),
    ("Asks", "Sorar"),
    ("Allowed", "İzinli"),
    ("Serves network", "Ağa hizmet verir"),
    ("Serves everybody", "Herkese hizmet verir"),
    ("Blocked", "Engelli"),
    ("Firewall rules", "Duvar kuralları"),
    ("Device", "Aygıt"),
    ("Brightness", "Parlaklık"),
    ("Not adjustable", "Ayarlanamıyor"),
    ("Power profile", "Güç profili"),
    ("Lid closed", "Kapak kapanınca"),
    ("Passphrase", "Parola"),
    ("Set", "Var"),
    ("Recovery key", "Yedek anahtar"),
    ("There is one", "Var"),
    ("Key in the TPM", "TPM'de anahtar"),
    ("A part of it", "Bir parçası"),
    ("No TPM", "TPM yok"),
    ("My files", "Dosyalarım"),
    ("Not sealed", "Mühürsüz"),
    ("Sealed", "Mühürlü"),
    ("Being sealed", "Mühürleniyor"),
    ("Being opened", "Açılıyor"),
    ("Locks by itself", "Kendi kilitlenir"),
    ("First choose a passphrase", "Önce bir parola seçin"),
    ("this machine has no TPM WolfOS can use", "bu makinede WolfOS'un kullanabildiği bir TPM yok"),
    ("they are sealed: `lock` and your passphrase open them first", "mühürlüler: önce `lock` ve parolanızla açın"),
    ("there is no disk: these files are only in memory", "disk yok: bu dosyalar yalnızca bellekte"),
    ("your files are being sealed, their names too; go on with your work.", "dosyalarınız adlarıyla birlikte mühürleniyor; işinize devam edin."),
    ("your files are being opened: then whoever has the disk reads them", "dosyalarınız açılıyor: sonra diski eline geçiren okur"),
    ("Power saver", "Güç tasarrufu"),
    ("Balanced", "Dengeli"),
    ("Performance", "Başarım"),
    ("Screen off", "Ekranı kapat"),
    ("Sleep", "Uyut"),
    ("Hibernate", "Diske uyut"),
    ("Screen size", "Ekran boyutu"),
    ("Second screen", "İkinci ekran"),
    ("right", "sağda"),
    ("left", "solda"),
    ("above", "üstte"),
    ("below", "altta"),
    ("mirror", "aynı görüntü"),
    ("white", "beyaz"),
    ("black", "siyah"),
    ("yellow", "sarı"),
    ("green", "yeşil"),
    ("pink", "pembe"),
    ("Saved to WolfFS: network.conf", "Kaydedildi, WolfFS: network.conf"),
    ("Kept in WolfFS: settings.conf", "Saklandığı yer, WolfFS: settings.conf"),
    ("Saved to WolfFS: settings.conf", "Kaydedildi, WolfFS: settings.conf"),
    ("Not saved: WolfFS refused it", "Kaydedilmedi: WolfFS geri çevirdi"),
    // WolfFiles.
    ("Trash", "Çöp"),
    ("the trash", "çöp"),
    ("no volume:", "birim yok:"),
    ("Boot archive (read-only)", "Başlangıç arşivi (salt okunur)"),
    ("KiB free,", "KiB boş,"),
    ("MiB free,", "MiB boş,"),
    ("KiB free", "KiB boş"),
    ("MiB free", "MiB boş"),
    ("Disk FAILED", "Disk BOZULDU"),
    ("Disk, saving", "Disk, yazıyor"),
    ("gen", "nesil"),
    ("files,", "dosya,"),
    ("of", "/"),
    ("(empty)", "(boş)"),
    ("folder", "klasör"),
    ("archive", "arşiv"),
    ("code", "kod"),
    ("document", "belge"),
    ("sound", "ses"),
    ("package", "paket"),
    ("data", "veri"),
    ("file", "dosya"),
    (": mount folder, read-only", ": bağlı klasör, salt okunur"),
    ("B, read-only archive", "B, salt okunur arşiv"),
    (": folder", ": klasör"),
    ("blocks, CRC 0x", "blok, CRC 0x"),
    ("Emptying", "Boşaltılıyor:"),
    ("Deleting", "Siliniyor:"),
    ("Copying", "Kopyalanıyor:"),
    ("Moving", "Taşınıyor:"),
    ("Putting back", "Geri konuyor:"),
    ("done. Escape stops.", "bitti. Escape durdurur."),
    (". Escape stops.", ". Escape durdurur."),
    ("But the disk failed: it may be lost.", "Ama disk bozuldu: kaybolabilir."),
    ("But the disk failed.", "Ama disk bozuldu."),
    ("The disk is still writing it.", "Disk hâlâ yazıyor."),
    ("Search:", "Ara:"),
    ("(Escape clears)", "(Escape siler)"),
    ("New folder:", "Yeni klasör:"),
    ("New file:", "Yeni dosya:"),
    ("Rename to:", "Yeni adı:"),
    ("R puts back, Delete deletes, E empties.", "R geri koyar, Delete siler, E boşaltır."),
    (": drop it on a folder.", ": bir klasöre bırakın."),
    (": drop them on a folder.", ": bir klasöre bırakın."),
    ("Let go to move it into /", "Bırakırsanız şuraya taşınır: /"),
    ("Copied", "Kopyalandı:"),
    ("Copied.", "Kopyalandı."),
    ("Cut", "Kesildi:"),
    (": open a folder, press V.", ": bir klasör açıp V'ye basın."),
    ("Reading", "Okunuyor:"),
    ("from the disk...", "(diskten)..."),
    ("Created.", "Oluşturuldu."),
    ("Renamed.", "Adı değişti."),
    ("Not done:", "Olmadı:"),
    ("Not done: names are 1 to 32 characters, no '/'.", "Olmadı: ad 1-32 karakter olur, '/' olmaz."),
    ("Not done: a folder of the archive can't be copied.", "Olmadı: arşivin klasörü kopyalanamaz."),
    ("Not done: file exceeds the operation buffer.", "Olmadı: dosya bu iş için çok büyük."),
    ("Not done: the mount is read-only.", "Olmadı: bağlı yer salt okunur."),
    ("Not done: something else is under way.", "Olmadı: başka bir iş sürüyor."),
    ("Not done: the folder is not empty.", "Olmadı: klasör boş değil."),
    ("Not done: a folder can't move into itself.", "Olmadı: klasör kendi içine taşınamaz."),
    ("Not done: that name is taken there.", "Olmadı: orada bu ad var."),
    ("Delete", "Silinsin mi:"),
    ("? Press Delete again.", "? Delete'e yine basın."),
    ("for good? Press Delete again.", "kalıcı silinsin mi? Delete'e yine basın."),
    ("entries? Press Delete again.", "öğe silinsin mi? Delete'e yine basın."),
    ("Delete for good:", "Kalıcı silinsin mi:"),
    ("Delete all of it for good? Press E again.", "Hepsi kalıcı silinsin mi? E'ye yine basın."),
    ("In the trash (T). Z puts it back.", "Çöpte (T). Z geri koyar."),
    ("Back in /", "Geri kondu: /"),
    ("The trash is empty.", "Çöp boş."),
    ("Stopped.", "Durduruldu."),
    ("Not in the trash: put it back first (R).", "Çöpteyken olmaz: önce geri koyun (R)."),
    ("Deleted.", "Silindi."),
    ("Moved.", "Taşındı."),
    ("in the trash", "çöpte"),
    ("(T). Z puts them back.", "(T). Z geri koyar."),
    ("moved", "taşındı"),
    ("copied", "kopyalandı"),
    ("put back", "geri kondu"),
    ("not:", "olmadı:"),
    ("name taken", "ad var"),
    ("not empty", "boş değil"),
    ("into itself", "kendi içine"),
    ("no space", "yer yok"),
    ("marked, files of", "işaretli, dosyalar"),
    ("B. Escape clears.", "B. Escape bırakır."),
    ("not_formatted", "biçimlenmemiş"),
    ("ejected", "çıkarıldı"),
    ("busy", "meşgul"),
    ("corrupt", "bozuk"),
    ("not_found", "bulunamadı"),
    ("too_large", "çok büyük"),
    ("not_empty", "boş değil"),
    ("into_itself", "kendi içine"),
    ("exists", "zaten var"),
    ("too_deep", "çok derin"),
    ("bad_name", "geçersiz ad"),
    ("is_a_folder", "klasör"),
    ("no_space", "yer yok"),
    ("read_only", "salt okunur"),
    ("directory_full", "klasör dolu"),
    ("error", "hata"),
    // WolfEditor.
    ("(no file)", "(dosya yok)"),
    ("Saved.", "Kaydedildi."),
    ("Saving: not on the disk yet.", "Kaydediliyor: daha diskte değil."),
    ("NOT saved: the disk failed.", "KAYDEDİLMEDİ: disk bozuldu."),
    ("Not saved: WolfFS refused the write.", "Kaydedilmedi: WolfFS yazmayı geri çevirdi."),
    ("Unsaved changes: Ctrl+S saves, Escape again closes.", "Kaydedilmedi: Ctrl+S kaydeder, yine Escape kapatır."),
    ("Not done: the text is full.", "Olmadı: metin dolu."),
    ("That edit was too large to undo.", "O değişiklik geri alınamayacak kadar büyüktü."),
    ("Not opened: not UTF-8 text, or too large.", "Açılmadı: UTF-8 metin değil ya da çok büyük."),
    ("No file to save to.", "Kaydedilecek dosya yok."),
    ("Save (Ctrl+S) or close this file first.", "Önce bu dosyayı kaydedin (Ctrl+S) ya da kapatın."),
    // WolfMonitor.
    ("CPUs", "İşlemciler"),
    ("avg", "ort."),
    ("% max", "% en çok"),
    ("Memory free", "Boş bellek"),
    ("PCI devices", "PCI aygıtı"),
    ("Display, net", "Ekran, ağ"),
    ("Storage", "Depolama"),
    ("Screen", "Ekran"),
    ("Commands run", "Komutlar"),
    ("Power", "Güç"),
    ("none", "yok"),
    ("Key, mouse IRQ", "Tuş, fare IRQ"),
    ("Files, gen", "Dosya, nesil"),
    ("Apps open", "Açık uygul."),
    ("Processes", "Süreçler"),
    ("live,", "canlı,"),
    ("ended", "bitti"),
    ("ready", "hazır"),
    ("sleeping", "uyuyor"),
    ("Processors", "İşlemciler"),
    ("Processors (Left, Right)", "İşlemciler (Sol, Sağ)"),
    ("no processor report", "işlemci bilgisi yok"),
    (", faults", ", arızalı"),
    ("Moves", "Taşıma"),
    (", recalls", ", geri çağrı"),
    ("kept", "kalan"),
    (", dropped", ", atılan"),
    ("Programs on CPUs", "İşlemcilerde programlar"),
    ("PID NAME    CPU MASK   MOVES USE", "PID AD      İŞL MASKE  TAŞ.  PAY"),
    ("no programs running", "çalışan program yok"),
    ("It is no longer there.", "Artık orada değil."),
    ("S  let go, to take it out", "S  bırak, çıkarmak için"),
    ("R  reset", "R  sıfırla"),
    ("Esc  the list", "Esc  liste"),
    ("There is no Bluetooth adapter.", "Bluetooth bağdaştırıcısı yok."), ("The adapter is not ready.", "Bağdaştırıcı hazır değil."),
    ("Type", "Yazın:"), ("and Enter on", "ve Enter, şunda:"), ("Have the device pair now.", "Aygıtı eşleşmeye alın."),
    ("Looking for devices", "Aygıtlar aranıyor"), ("Look for keyboards and mice", "Klavye ve fare ara"),
    ("in use", "kullanımda"), ("not here", "burada değil"), ("found", "bulundu"), ("a device without a name", "adsız bir aygıt"),
    ("Paired only until the restart", "Yeniden başlatana dek eşli"), ("Enter: look", "Enter: ara"), ("Enter: pair", "Enter: eşleştir"),
    ("Enter: forget", "Enter: unut"), ("Enter once more forgets it", "Bir daha Enter: unutulur"),
    ("another device is being paired", "başka bir aygıt eşleşiyor"), ("too many devices are connected", "çok fazla aygıt bağlı"),
    ("too many are known: forget one", "çok fazla eşli aygıt: birini unutun"), ("it is not a keyboard or a mouse", "klavye ya da fare değil"), ("it is in use", "kullanımda"),
    ("None paired", "Eşli aygıt yok"), ("No adapter", "Bağdaştırıcı yok"),
    ("Device errors, the newest last", "Aygıt hataları, en yenisi sonda"),
    ("No device had trouble.", "Hiçbir aygıtta sorun olmadı."),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;
    use std::vec::Vec;

    fn said(text: &str) -> String {
        let mut out = Vec::new();
        say(text.as_bytes(), Language::Turkish, &mut |part| out.extend_from_slice(part));
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn no_word_is_there_twice_or_bare_or_acts() {
        for (n, (english, turkish)) in TURKISH.iter().enumerate() {
            assert!(TURKISH[..n].iter().all(|(other, _)| other != english), "{english}");
            for word in [english, turkish] {
                assert!(!word.is_empty() && word.trim() == *word && !word.chars().any(char::is_control), "{word:?}");
            }
        }
    }

    #[test]
    fn what_is_around_a_word_stays() {
        assert_eq!(said("\r\n\x1b[2K \x1b[7m Search: "), "\r\n\x1b[2K \x1b[7m Ara: ");
        assert_eq!(said(" Copied."), " Kopyalandı.");
        assert_eq!(said("Copied by hand"), "Copied by hand");
        for same in ["", " ", "\x1b[m", "\x1b[", "\x1b", "42", "\r\n"] {
            assert_eq!(said(same), same);
        }
        let mut out = Vec::new();
        say(b" Copied.", Language::English, &mut |part| out.extend_from_slice(part));
        assert_eq!(out, b" Copied.");
        // What is no text is let through.
        assert_eq!(parts(b" \xff ", Language::Turkish).concat(), b" \xff ");
    }

    #[test]
    fn columns_stay_where_they_are() {
        assert_eq!(said("Screen reader    ").chars().count(), 17);
        assert_eq!(said("Language         "), "Dil              ");
        // One wider than its column still has a space after it.
        assert_eq!(said("live,  "), "canlı, ");
        assert_eq!((width(b" folder", Language::Turkish), width(b" folder", Language::English)), (7, 7));
    }
}
