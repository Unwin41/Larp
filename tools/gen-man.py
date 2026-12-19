#!/usr/bin/env python3
"""base/usr/share/man/*.txt kılavuz sayfalarını üretir (yardim programı okur).

Her sayfa düz metindir; satır başındaki BÜYÜK HARFLİ satırlar bölüm başlığıdır.
Yeniden üretmek için: python3 tools/gen-man.py
"""
import os, textwrap

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "base", "usr", "share", "man")

# ad: (özet, kullanım, açıklama, [(seçenek, açıklama)], [örnekler], [ilgili])
P = {}

def page(name, summary, usage, desc, opts=(), examples=(), see=()):
    P[name] = (summary, usage, desc, list(opts), list(examples), list(see))

# ───────────────────────────── Dosyalar ─────────────────────────────
page("ls", "dizin içeriğini listeler", "ls [-l] [-a] [-d] [-1] [-H] [YOL...]",
     "Dizinlerin içeriğini ya da dosyaların bilgisini yazar. Yol verilmezse çalışma dizini listelenir. "
     "Dizinler mavi, çalıştırılabilir dosyalar yeşil, sembolik bağlar camgöbeği gösterilir.",
     [("-l", "ayrıntılı: kip, bağ sayısı, sahip, grup, boyut, tarih"), ("-a", "nokta ile başlayan gizli dosyaları da göster"),
      ("-d", "dizinin içini değil kendisini göster"), ("-1", "satır başına bir ad"), ("-H", "boyutları okunabilir yaz (KB, MB)")],
     ["ls -l /etc", "ls -la ~"], ["tree", "find", "stat"])
page("cat", "dosyaları birleştirip yazar", "cat [-n] [DOSYA...]",
     "Dosyaların içeriğini sırayla standart çıkışa yazar. Dosya verilmezse ya da '-' verilirse standart giriş okunur.",
     [("-n", "satırları numaralandır")], ["cat /etc/motd", "cat a.txt b.txt > ikisi.txt"], ["less", "head", "tail"])
page("cp", "dosya kopyalar", "cp [-r] [-v] KAYNAK... HEDEF",
     "Dosyaları kopyalar. Birden çok kaynak varsa hedef bir dizin olmalıdır.",
     [("-r", "dizinleri içerikleriyle birlikte kopyala"), ("-v", "kopyalanan her dosyayı yaz")],
     ["cp notlar.txt yedek.txt", "cp -r belgeler /mnt/usb0p1/"], ["mv", "rm", "ln"])
page("mv", "dosya taşır ya da yeniden adlandırır", "mv KAYNAK... HEDEF",
     "Dosyaları taşır. Aynı dosya sisteminde yeniden adlandırma anında yapılır; farklı sistemler arasında kopyalayıp siler.",
     [], ["mv eski.txt yeni.txt", "mv *.wav muzik/"], ["cp", "rm"])
page("rm", "dosya ve dizinleri siler", "rm [-r] [-f] [-v] YOL...",
     "Dosyaları siler. Silinen dosya geri getirilemez.",
     [("-r", "dizinleri içerikleriyle birlikte sil"), ("-f", "olmayan dosyaları ve hataları yok say"), ("-v", "silinen her yolu yaz")],
     ["rm gecici.txt", "rm -r eski_dizin"], ["rmdir", "mv"])
page("mkdir", "dizin oluşturur", "mkdir [-p] DİZİN...", "Yeni dizinler oluşturur.",
     [("-p", "gereken ara dizinleri de oluştur, varsa hata verme")], ["mkdir -p projeler/larp/notlar"], ["rmdir"])
page("rmdir", "boş dizinleri siler", "rmdir DİZİN...", "Boş dizinleri siler; içi dolu dizin için rm -r kullanın.", [], ["rmdir eski"], ["rm", "mkdir"])
page("touch", "dosya oluşturur ya da zamanını günceller", "touch DOSYA...",
     "Dosya yoksa boş olarak oluşturur, varsa değişiklik zamanını şimdiye çeker.", [], ["touch yeni.txt"], ["stat"])
page("ln", "bağ oluşturur", "ln [-s] [-f] HEDEF [BAĞ]",
     "Sabit bağ (aynı dosyaya ikinci ad) ya da -s ile sembolik bağ (yola işaret eden özel dosya) oluşturur.",
     [("-s", "sembolik bağ"), ("-f", "bağ adı varsa üzerine yaz")], ["ln -s /mnt/usb0p1 usb", "ln veri.txt veri-bag.txt"], ["readlink", "ls"])
page("readlink", "sembolik bağın hedefini yazar", "readlink [-f] YOL...",
     "Sembolik bağın gösterdiği yolu yazar.", [("-f", "bütün bağları çözüp tam kanonik yolu yaz")], ["readlink -f ~/usb"], ["ln"])
page("chmod", "dosya izinlerini değiştirir", "chmod [-R] KİP DOSYA...",
     "İzinleri sayısal (755) ya da simgesel (u+x, go-w, a=r) kiple değiştirir. Yalnızca dosyanın sahibi ya da kök değiştirebilir.",
     [("-R", "dizinlerde özyinelemeli")], ["chmod 644 notlar.txt", "chmod u+x betik.sh"], ["chown", "ls", "stat"])
page("chown", "dosya sahibini değiştirir", "chown [-R] KULLANICI[:GRUP] DOSYA...",
     "Dosyanın sahibini ve grubunu değiştirir. Yalnızca kök kullanabilir.", [("-R", "dizinlerde özyinelemeli")],
     ["chown larp:larp /home/larp/dosya"], ["chmod", "id"])
page("stat", "dosya bilgisini gösterir", "stat YOL...",
     "Boyut, tür, kip, sahip, bağ sayısı, inode ve zamanları yazar.", [], ["stat /etc/passwd"], ["ls"])
page("find", "dizin ağacında dosya arar", "find [YOL...] [-name DESEN] [-iname DESEN] [-type f|d] [-maxdepth N]",
     "Verilen dizinlerin altında koşula uyan yolları yazar. Desenlerde * ve ? kullanılabilir.",
     [("-name DESEN", "ada göre (büyük/küçük harf duyarlı)"), ("-iname DESEN", "ada göre (duyarsız)"),
      ("-type f|d", "yalnızca dosyalar ya da dizinler"), ("-maxdepth N", "en çok N düzey in")],
     ["find / -name '*.conf'", "find ~ -type d -maxdepth 1"], ["ls", "grep", "xargs"])
page("tree", "dizin ağacını çizer", "tree [-a] [-L DÜZEY] [YOL]", "Dizinleri ve dosyaları ağaç biçiminde gösterir.",
     [("-a", "gizli dosyaları da göster"), ("-L DÜZEY", "en çok bu kadar derin")], ["tree -L 2 /usr"], ["ls", "find"])
page("du", "disk kullanımını gösterir", "du [-s] [-h] [-d DERİNLİK] [YOL...]", "Dizinlerin kapladığı alanı yazar.",
     [("-s", "yalnızca toplam"), ("-h", "okunabilir boyutlar"), ("-d N", "bu derinliğe kadar alt dizinleri ayrıca yaz")],
     ["du -sh /home/larp"], ["df"])
page("df", "dosya sistemlerinin doluluğunu gösterir", "df", "Bağlı her dosya sisteminin toplam, kullanılan ve boş alanını yazar.", [], ["df"], ["du", "mount", "lsblk"])
page("basename", "yolun son bileşenini yazar", "basename YOL [SONEK]", "Yolun dosya adı kısmını, istenirse soneki atarak yazar.", [], ["basename /a/b/muzik.wav .wav"], ["dirname"])
page("dirname", "yolun dizin kısmını yazar", "dirname YOL", "Yolun son bileşen dışındaki kısmını yazar.", [], ["dirname /a/b/c.txt"], ["basename"])
page("hexdump", "dosyanın onaltılık dökümünü yazar", "hexdump [-n BAYT] [DOSYA]",
     "Baytları onaltılık ve ASCII olarak, 16'şar bayt yazar.", [("-n BAYT", "yalnızca ilk BAYT bayt")], ["hexdump -n 64 /bin/hello"], ["cat"])

# ───────────────────────────── Metin işleme ─────────────────────────────
page("grep", "desene uyan satırları bulur", "grep [-i] [-v] [-n] [-c] [-l] [-r] [-q] [-e DESEN] DESEN [DOSYA...]",
     "Düzenli ifadeye (genişletilmiş sözdizimi) uyan satırları yazar. İfadeler: . [..] [^..] [[:alpha:]] * + ? {m,n} ( ) | ^ $ \\b \\d \\w \\s ve \\1..\\9.",
     [("-i", "büyük/küçük harf duyarsız"), ("-v", "uymayanları yaz"), ("-n", "satır numarası"), ("-c", "yalnızca sayı"),
      ("-l", "yalnızca dosya adları"), ("-r", "dizinlerde özyinelemeli"), ("-q", "hiçbir şey yazma, yalnızca çıkış kodu"),
      ("-e DESEN", "deseni açıkça ver (- ile başlayan desenler için)")],
     ["grep -n hata /var/log/*", "dmesg | grep -i usb", "grep -r 'fn main' /usr/include"], ["sed", "find"])
page("sed", "akış düzenleyici", "sed [-n] [-E] [-i[SONEK]] [-s] [-e BETİK]... [-f DOSYA] [BETİK] [DOSYA...]",
     "Girdiyi satır satır betikteki komutlarla düzenler. Adresler: N, $, /ifade/, ilk~adım, A1,A2 aralığı, ! ile tersi. "
     "Komutlar: s/ifade/yerine/bayraklar (g p i N), d D p P q Q a i c y = l n N h H g G x { } :etiket b t T. "
     "Yerine koymada & bütün eşleşme, \\1..\\9 gruplardır. Öntanımlı temel sözdiziminde gruplar \\( \\) ile yazılır; -E ile ( ).",
     [("-n", "yalnızca p ile istenenleri yaz"), ("-E", "genişletilmiş düzenli ifade"), ("-i[SONEK]", "dosyayı yerinde düzenle (SONEK verilirse yedek al)"),
      ("-s", "dosyaları ayrı ayrı işle"), ("-e BETİK", "betik ekle (birden çok kez)"), ("-f DOSYA", "betiği dosyadan oku")],
     ["sed 's/eski/yeni/g' a.txt", "sed -n '10,20p' uzun.txt", "sed -E 's/([0-9]+)-([0-9]+)/\\2-\\1/' tarih.txt", "sed -i.yedek '/^#/d' ayar.conf"],
     ["grep", "tr", "cut"])
page("cut", "satırlardan alan ya da karakter seçer", "cut -f LİSTE [-d AYRAÇ] [-s] [DOSYA...]  |  cut -c LİSTE [DOSYA...]",
     "LİSTE 1,3,5-7,9- gibi 1 tabanlı konumlardır.", [("-f LİSTE", "alanlar (öntanımlı ayraç sekme)"), ("-d AYRAÇ", "alan ayracı"),
      ("-s", "ayraç içermeyen satırları atla"), ("-c LİSTE", "karakterler")], ["cut -d: -f1,7 /etc/passwd", "echo abcdef | cut -c2-4"], ["tr", "sed"])
page("tr", "karakterleri çevirir ya da siler", "tr [-c] [-d] [-s] KÜME1 [KÜME2]",
     "Standart girişteki KÜME1 karakterlerini KÜME2'dekilere çevirir. Kümeler a-z aralıkları, \\n \\t kaçışları ve [:lower:] [:upper:] [:digit:] [:alpha:] [:alnum:] [:space:] [:punct:] sınıflarını içerebilir.",
     [("-d", "KÜME1'dekileri sil"), ("-s", "art arda tekrarları teke indir"), ("-c", "KÜME1'in tümleyenini kullan")],
     ["echo merhaba | tr a-z A-Z", "tr -d '\\r' < dos.txt > unix.txt", "tr -cd '[:digit:]'"], ["sed", "cut"])
page("sort", "satırları sıralar", "sort [-n] [-r] [-u] [-f] [-k ALAN] [DOSYA...]", "Satırları sıralayıp yazar.",
     [("-n", "sayısal"), ("-r", "ters"), ("-u", "yinelenenleri at"), ("-f", "büyük/küçük harf duyarsız"), ("-k ALAN", "boşlukla ayrılmış ALAN. sütuna göre")],
     ["ps | sort -n -k5 -r | head -5"], ["uniq", "wc"])
page("uniq", "ardışık tekrarları birleştirir", "uniq [-c] [-d] [-u] [DOSYA]", "Art arda gelen aynı satırları teke indirir (önce sort kullanın).",
     [("-c", "tekrar sayısını yaz"), ("-d", "yalnızca tekrarlananlar"), ("-u", "yalnızca tekrarlanmayanlar")], ["sort sozcukler.txt | uniq -c"], ["sort"])
page("wc", "satır, sözcük ve bayt sayar", "wc [-l] [-w] [-c] [-m] [DOSYA...]", "Seçenek verilmezse satır, sözcük ve bayt sayısını yazar.",
     [("-l", "satır"), ("-w", "sözcük"), ("-c", "bayt"), ("-m", "karakter")], ["wc -l *.rs"], ["cat"])
page("head", "ilk satırları yazar", "head [-n N] [DOSYA...]", "Dosyaların ilk N (öntanımlı 10) satırını yazar.", [("-n N", "satır sayısı")], ["head -n 3 /etc/passwd"], ["tail", "less"])
page("tail", "son satırları yazar", "tail [-n N] [-f] [DOSYA]", "Son N (öntanımlı 10) satırı yazar.",
     [("-n N", "satır sayısı"), ("-f", "dosya büyüdükçe yeni satırları yazmayı sürdür (Ctrl+C ile çık)")], ["tail -f /tmp/gunluk"], ["head", "less"])
page("tee", "girişi hem çıkışa hem dosyalara yazar", "tee [-a] DOSYA...", "Standart girişi standart çıkışa ve dosyalara kopyalar.",
     [("-a", "dosyaların sonuna ekle")], ["make 2>&1 | tee derleme.txt"], ["cat"])
page("less", "sayfalayıcı", "less [DOSYA]",
     "Metni sayfa sayfa gösterir. Tuşlar: ↑/↓ satır, Boşluk/PgDn sayfa, b/PgUp geri, g/G baş/son, /desen ara, n sonraki eşleşme, q çıkış.",
     [], ["less /home/larp/BENIOKU.txt", "dmesg | less"], ["more", "cat", "head"])
page("more", "sayfalayıcı (less ile aynı)", "more [DOSYA]", "less programının diğer adı.", [], [], ["less"])
page("diff", "iki dosyayı karşılaştırır", "diff [-u] [-U N] [-q] [-r] ESKİ YENİ",
     "Farkları birleşik (unified) biçimde yazar. Çıkış kodu: 0 aynı, 1 farklı, 2 hata.",
     [("-u", "birleşik biçim (öntanımlı)"), ("-U N", "bağlam satırı sayısı (öntanımlı 3)"), ("-q", "yalnızca farklı olup olmadığını söyle"),
      ("-r", "dizinleri özyinelemeli karşılaştır")], ["diff -u eski.c yeni.c", "diff -r yedek/ calisma/"], ["sed", "cmp"])
page("xargs", "girişteki öğelerle komut çalıştırır", "xargs [-n N] [-I YER] [-0] [-d AYRAÇ] [-t] [-r] [KOMUT [ARG...]]",
     "Standart girişten okunan öğeleri KOMUT'a argüman olarak verir. Komut yoksa echo kullanılır.",
     [("-n N", "her çalıştırmada en çok N öğe"), ("-I YER", "her satır için bir kez çalıştır, YER yerine satırı koy"),
      ("-0", "öğeler NUL ile ayrılmış"), ("-d AYRAÇ", "öğe ayracı"), ("-t", "çalıştırmadan önce komutu yaz"), ("-r", "girdi boşsa çalıştırma")],
     ["find . -name '*.tmp' | xargs rm", "ls *.wav | xargs -I {} play {}"], ["find"])
page("seq", "sayı dizisi yazar", "seq [İLK [ARTIŞ]] SON", "İLK'ten (öntanımlı 1) SON'a kadar sayıları yazar.", [], ["seq 5", "seq 0 5 100"], ["yes"])
page("yes", "aynı satırı sürekli yazar", "yes [METİN]", "Durdurulana dek METİN'i (öntanımlı y) yazar.", [], ["yes | head -3"], ["seq"])
page("echo", "argümanları yazar", "echo [-n] [-e] [METİN...]",
     "Argümanları aralarına boşluk koyarak yazar. lsh'nin yerleşik echo'su da aynı seçenekleri tanır.",
     [("-n", "sonda satır sonu yazma"), ("-e", "\\n \\t \\\\ kaçışlarını yorumla")], ["echo -e 'a\\tb'"], ["lsh"])

# ───────────────────────────── Arşiv ─────────────────────────────
page("tar", "arşiv oluşturur, açar, listeler", "tar -c|-x|-t [-z] [-v] -f ARŞİV [-C DİZİN] [YOL...]",
     "USTAR biçiminde arşiv. Uzun adlar USTAR önekiyle ya da GNU uzun ad kaydıyla saklanır. Açarken gzip kendiliğinden tanınır; "
     "mutlak yollar ve .. içeren yollar güvenlik için açılmaz.",
     [("-c", "oluştur"), ("-x", "aç"), ("-t", "listele"), ("-z", "gzip ile sıkıştır"), ("-v", "ayrıntılı"),
      ("-f ARŞİV", "arşiv dosyası (- : standart giriş/çıkış)"), ("-C DİZİN", "bu dizinde çalış")],
     ["tar -czf yedek.tgz belgeler", "tar -tzf yedek.tgz", "tar -xf yedek.tgz -C /tmp"], ["gzip"])
page("gzip", "gzip ile sıkıştırır ya da açar", "gzip [-d] [-c] [-k] [-f] [-1..-9] [DOSYA...]",
     "DOSYA'yı DOSYA.gz olarak sıkıştırır ve özgününü siler. Dosya verilmezse standart girişten standart çıkışa çalışır.",
     [("-d", "aç (gunzip)"), ("-c", "standart çıkışa yaz, dosyaları değiştirme"), ("-k", "özgün dosyayı silme"),
      ("-f", "var olan çıktının üzerine yaz"), ("-1..-9", "sıkıştırma düzeyi (öntanımlı 6)")],
     ["gzip -9 kayit.txt", "gzip -dc arsiv.gz | less"], ["gunzip", "tar"])
page("gunzip", "gzip dosyasını açar", "gunzip [-c] [-k] [-f] DOSYA.gz...", "gzip -d ile aynıdır.", [], ["gunzip kayit.txt.gz"], ["gzip"])

# ───────────────────────────── Süreçler ve sistem ─────────────────────────────
page("ps", "süreçleri listeler", "ps [-t]", "Süreçlerin numarasını, sahibini, durumunu, belleğini ve işlemci süresini yazar.",
     [("-t", "çekirdek iş parçacıklarını da göster")], ["ps"], ["top", "kill"])
page("top", "canlı süreç izleyici", "top", "İşlemci ve bellek kullanımını ve süreçleri saniyede bir yeniler. q ile çıkılır.", [], [], ["ps"])
page("kill", "süreçlere sinyal gönderir", "kill [-SİNYAL] PID|AD|-PGID...  |  kill -l",
     "Öntanımlı sinyal TERM'dir. lsh içinde %1 gibi iş numaraları da kullanılabilir.",
     [("-SİNYAL", "ör. -9, -KILL, -STOP, -CONT"), ("-l", "sinyalleri listele")], ["kill 42", "kill -STOP 42", "kill %1"], ["ps", "lsh"])
page("nice", "komutu değiştirilmiş öncelikle çalıştırır", "nice [-n N] KOMUT [ARG...]",
     "N öntanımlı 10'dur; -20 en yüksek, 19 en düşük önceliktir. Argümansız çağrılırsa geçerli önceliği yazar.", [], ["nice -n 15 stress"], ["renice"])
page("renice", "çalışan sürecin önceliğini değiştirir", "renice N PID...  |  renice N -t TID...", "", [], ["renice 5 42"], ["nice"])
page("time", "komutun süresini ölçer", "time KOMUT [ARG...]",
     "Komutun gerçek (duvar saati) ve işlemci süresini yazar. lsh'nin yerleşik time öneki yalnızca gerçek süreyi yazar; bu program için /bin/time yazın.",
     [], ["/bin/time sort buyuk.txt"], ["watch"])
page("watch", "komutu aralıklarla yeniden çalıştırır", "watch [-n SANİYE] [-t] KOMUT...",
     "Ekranı temizleyip KOMUT'u (lsh ile) her SANİYE'de bir (öntanımlı 2) çalıştırır. Ctrl+C ile çıkılır.",
     [("-n SANİYE", "aralık (ondalık olabilir)"), ("-t", "başlık satırını gösterme")], ["watch -n 1 'netstat'"], ["top"])
page("sleep", "bekler", "sleep SANİYE", "Belirtilen süre kadar bekler; ondalık olabilir (1.5).", [], ["sleep 0.5"], [])
page("env", "ortamı gösterir ya da değiştirerek komut çalıştırır", "env [-i] [-u AD] [AD=DEĞER...] [KOMUT [ARG...]]",
     "Argümansız ortam değişkenlerini yazar.", [("-i", "boş ortamla başla"), ("-u AD", "AD değişkenini çıkar")], ["env LANG=tr komut"], ["lsh"])
page("which", "komutun yolunu bulur", "which KOMUT...", "PATH içinde komutu arar.", [], ["which lua"], ["lsh"])
page("test", "koşul sınar", "test İFADE  |  [ İFADE ]",
     "Betikler için koşul sınaması. lsh'de test ve [ yerleşiktir; bu program başka kabuklar içindir. "
     "İfadeler: -e/-f/-d/-s yol, -z/-n dize, a = b, a != b, a -eq/-ne/-lt/-le/-gt/-ge b, ! ifade.",
     [], ["test -f /etc/motd && echo var"], ["lsh", "betik"])
page("uname", "sistem adı ve sürümü", "uname [-a] [-n] [-r] [-m]", "",
     [("-a", "hepsi"), ("-n", "ana makine adı"), ("-r", "çekirdek sürümü"), ("-m", "mimari")], ["uname -a"], ["larpfetch"])
page("uptime", "açık kalma süresi", "uptime", "Açılıştan beri geçen süreyi ve işlemci yükünü yazar.", [], [], ["top"])
page("free", "bellek kullanımı", "free", "Toplam, kullanılan ve boş belleği yazar.", [], [], ["top"])
page("date", "tarih ve saat", "date [-u] [-s]", "Yerel saati (/etc/timezone'a göre) yazar.",
     [("-u", "UTC olarak"), ("-s", "Unix zamanı (saniye)")], ["date"], ["ntp"])
page("dmesg", "çekirdek günlüğü", "dmesg", "Çekirdeğin açılıştan beri yazdığı iletileri gösterir.", [], ["dmesg | grep usb"], [])
page("larpfetch", "logolu sistem özeti", "larpfetch", "Sürüm, işlemci, bellek, disk ve ağ özetini logoyla yazar.", [], [], ["uname"])
page("larp-rapor", "donanım raporu", "larp-rapor", "Gerçek donanımda hata bildirimi için ACPI, PCI, disk ve ağ bilgisini toplar.", [], [], ["lspci", "lsblk"])
page("lspci", "PCI aygıtları", "lspci", "PCI veri yolundaki aygıtları ve sürücülerini listeler.", [], [], ["lsblk"])
page("lsblk", "diskler ve bölümler", "lsblk", "Diskleri, bölümleri, boyutlarını ve bağlama noktalarını gösterir.", [], [], ["mount", "bolum"])
page("clear", "ekranı temizler", "clear", "Terminali temizler (Ctrl+L de olur).", [], [], [])
page("shutdown", "sistemi kapatır", "shutdown", "Diskleri eşitleyip ACPI ile kapatır.", [], [], ["reboot"])
page("reboot", "sistemi yeniden başlatır", "reboot", "", [], [], ["shutdown"])
page("sync", "önbelleği diske yazar", "sync", "Bekleyen bütün yazmaları disklere gönderir.", [], [], ["umount"])
page("stress", "dayanıklılık testi", "stress [-q] [-v] [-r TUR] [-t TESTLER]",
     "Süreç, boru, bellek ve ağ dayanıklılık testleri; sonunda bellek sızıntısı denetimi.",
     [("-q", "yalnızca hataları yaz"), ("-v", "ayrıntılı"), ("-r TUR", "tur sayısı"), ("-t TESTLER", "virgülle seçili testler")], [], ["systest"])
page("systest", "sistem çağrısı testleri", "systest", "Çekirdeğin sistem çağrılarını sınar (geliştirme için).", [], [], ["stress", "fstest"])
page("fstest", "dosya sistemi testi", "fstest DİZİN", "Verilen dizinde dosya işlemlerini sınar (ör. bir FAT32 ya da ext2 diskinde).", [], ["fstest /mnt/vda1"], ["systest"])
page("hello", "örnek program", "hello [ARG...]", "Argümanlarını ve birkaç terminal özelliğini gösteren örnek Rust programı.", [], [], ["merhaba"])
page("init", "ilk kullanıcı süreci", "init", "Çekirdek tarafından başlatılır: karşılama, saat eşitleme (ntp), login ve sahipsiz süreçleri toplama.", [], [], ["login", "ntp"])
page("minish", "küçük yedek kabuk", "minish", "lsh bulunamazsa kullanılan çok küçük kabuk: cd, pwd, exit ve program çalıştırma.", [], [], ["lsh"])

# ───────────────────────────── Kullanıcılar ─────────────────────────────
page("login", "oturum açar", "login", "Kullanıcı adı ve parola sorar, kullanıcının kabuğunu başlatır.", [], [], ["su", "passwd"])
page("su", "başka kullanıcı olarak çalıştırır", "su [-] [KULLANICI] [-c KOMUT]",
     "Hedef kullanıcının (öntanımlı kök) parolasını doğrulayıp kabuk ya da komut çalıştırır.",
     [("-", "oturum kabuğu: kullanıcının ev dizinine geç"), ("-c KOMUT", "yalnızca bu komutu çalıştır")], ["su -c 'ntp'", "su - ali"], ["id", "passwd"])
page("passwd", "parola değiştirir", "passwd [-d|-l] [KULLANICI]",
     "Kendi parolanızı değiştirir (eskisi sorulur). Kök başka kullanıcılarınkini değiştirebilir.",
     [("-d", "(kök) parolayı kaldır"), ("-l", "(kök) hesabı kilitle")], ["passwd"], ["su", "useradd"])
page("useradd", "kullanıcı ekler", "useradd [-c AÇIKLAMA] [-G GRUP,...] [-s KABUK] [-p PAROLA] AD",
     "Yeni kullanıcı ve ev dizini oluşturur. Yalnızca kök.", [("-c", "açıklama"), ("-G", "ek gruplar"), ("-s", "kabuk"), ("-p", "parola")],
     ["su -c 'useradd -p gizli ali'"], ["passwd", "id"])
page("id", "kimlikleri gösterir", "id [-u|-g|-G] [-n]", "Kullanıcı ve grup kimliklerini yazar.",
     [("-u", "kullanıcı kimliği"), ("-g", "grup kimliği"), ("-G", "tüm gruplar"), ("-n", "sayı yerine ad")], ["id"], ["whoami"])
page("whoami", "etkin kullanıcının adı", "whoami", "", [], [], ["id"])

# ───────────────────────────── Diskler ─────────────────────────────
page("mount", "dosya sistemi bağlar", "mount [AYGIT DİZİN]", "Argümansız bağlı sistemleri listeler. FAT32 ve ext2 tanınır; USB bellekler /mnt altına kendiliğinden bağlanır.",
     [], ["mount sda1 /mnt/disk"], ["umount", "lsblk"])
page("umount", "dosya sistemini ayırır", "umount DİZİN...", "Önce bekleyen yazmaları diske gönderir.", [], ["umount /mnt/usb0p1"], ["mount", "sync"])
page("mkfs", "bölümü biçimlendirir", "mkfs [-t ext2|fat] [-L ETİKET] [-f] AYGIT",
     "Bölümde yeni dosya sistemi oluşturur; içindeki her şey silinir. mkfs.ext2 ve mkfs.fat adlarıyla da çağrılabilir.",
     [("-t", "dosya sistemi türü"), ("-L", "etiket"), ("-f", "onay sorma")], ["mkfs -t ext2 -L veri vdb1"], ["bolum", "mount"])
page("bolum", "bölüm tablosu aracı (GPT)", "bolum [DİSK [gpt | ekle BOYUT TÜR [AD] | sil N]]",
     "Diskleri ve GPT bölümlerini gösterir, oluşturur, siler. Boyut 64M, 2G ya da kalan olabilir; türler efi, linux, veri, takas, bios.",
     [], ["bolum", "bolum vdb gpt", "bolum vdb ekle kalan linux veri"], ["mkfs", "lsblk", "kur"])
page("kur", "Larp'ı diske kurar", "kur DİSK",
     "GPT, EFI ve BIOS önyükleme bölümleri ile ext2 kök oluşturup sistemi kopyalar. Diskteki her şey silinir; onay istenir.",
     [], ["kur vda"], ["bolum", "mkfs"])

# ───────────────────────────── Ağ ─────────────────────────────
page("ifconfig", "ağ arayüzlerini gösterir", "ifconfig", "Adres, maske, ağ geçidi, DNS ve trafik sayaçlarını yazar. Adres DHCP ile alınır.", [], [], ["ping", "netstat"])
page("ping", "ICMP yankı gönderir", "ping [-c SAYI] [-i MS] [-s BOYUT] HEDEF", "",
     [("-c SAYI", "istek sayısı (öntanımlı 4, 0 = sonsuz)"), ("-i MS", "aralık"), ("-s BOYUT", "yük boyu")], ["ping -c 3 10.0.2.2"], ["host"])
page("host", "DNS ile ad çözer", "host AD...", "Ana makine adlarının IPv4 adresini yazar.", [], ["host larp.org"], ["ping"])
page("netstat", "bağlantıları listeler", "netstat [-a]", "Açık TCP bağlantılarını ve UDP portlarını yazar.", [("-a", "kapanmakta olanları da göster")], [], ["nc"])
page("nc", "TCP üzerinden veri aktarır", "nc [-v] ANA_MAKİNE PORT  |  nc -l [-v] PORT", "Standart girişi bağlantıya, bağlantıdan geleni standart çıkışa aktarır.",
     [("-l", "dinle (sunucu)"), ("-v", "ayrıntılı")], ["nc -l 9000 > gelen.txt", "echo merhaba | nc 10.0.2.2 9000"], ["httpd", "fetch"])
page("fetch", "HTTP/HTTPS ile indirir", "fetch [-o DOSYA | -O] [-i] [-q] [-c KÖKLER.pem] [-k] [-R] [-0] [-E SERTİFİKA [-K ANAHTAR]] [-x VEKİL] [-d VERİ] URL...",
     "HTTP/1.1 ya da TLS 1.3 üzerinden indirir, yönlendirmeleri izler. Sertifika zinciri /etc/ssl/certs.pem'deki köklere göre denetlenir. "
     "Sunucu OCSP yanıtı zımbalamışsa o doğrulanır; zımbalamamışsa sertifikadaki OCSP yanıtlayıcısına sorulur (iptal edilmişse bağlantı reddedilir). "
     "Oturum biletleri ~/.tls-oturum altında saklanır ve aynı güven ayarıyla sonraki bağlantıda kullanılır.",
     [("-o DOSYA", "çıktıyı dosyaya yaz"), ("-i", "yanıt başlıklarını ve TLS bilgisini göster"), ("-q", "ilerleme yazma"),
      ("-c DOSYA", "ek güvenilen kökler (PEM)"), ("-k", "sertifikayı denetleme (güvensiz)"),
      ("-R", "iptal durumu denetlenemezse reddet"), ("-E DOSYA", "sunucu isterse gönderilecek istemci sertifikası (PEM)"),
      ("-K DOSYA", "istemci sertifikasının gizli anahtarı (verilmezse -E dosyasında aranır)"),
      ("-0", "saklı oturum izin veriyorsa GET isteğini 0-RTT erken veri olarak gönder (yeniden oynatılabilir)"), ("-O", "her URL'yi kendi adıyla kaydet"), ("-d VERİ", "POST ile gönder"), ("-x http://ad:port", "vekil; verilmezse https_proxy / http_proxy")],
     ["fetch -o sayfa.html https://www.lua.org/", "fetch -i https://pypi.org/simple/"], ["httpd", "ntp"])
page("httpd", "basit web sunucusu", "httpd [-p PORT] [DİZİN]", "DİZİN'i (öntanımlı /) HTTP ile sunar; öntanımlı port 80.", [], ["httpd -p 8080 ~/site &"], ["fetch"])
page("ntp", "saati ağdan eşitler", "ntp [-n] [-q] [-p PORT] [SUNUCU]",
     "SNTP ile saat farkını ölçer ve duvar saatini (ve RTC'yi) ayarlar; ayarlamak kök ister. Açılışta init çalıştırır; sunucu /etc/ntp'den okunur, 'kapali' yazılırsa eşitleme yapılmaz.",
     [("-n", "yalnızca farkı göster"), ("-q", "sessiz"), ("-p PORT", "sunucu portu")], ["ntp -n", "su -c ntp"], ["date"])

# ───────────────────────────── Ses ve donanım ─────────────────────────────
page("play", "WAV ve FLAC çalar", "play [-v SES] [-q] DOSYA...", "WAV (PCM 8/16/24/32 bit ve kayan nokta) ve FLAC; her örnekleme hızı 48 kHz'e çevrilir.",
     [("-v SES", "bu çalma için ses düzeyi (0-100)"), ("-q", "sessiz")], ["play /usr/share/sounds/acilis.wav", "play /usr/share/muzik/sabah.flac"], ["volume", "beep", "masaustu"])
page("beep", "bip sesi", "beep [-f HZ] [-l MS] [-r SAYI] [-d MS]", "",
     [("-f HZ", "frekans (880)"), ("-l MS", "süre (150)"), ("-r SAYI", "tekrar"), ("-d MS", "tekrarlar arası")], ["beep -f 440 -l 500"], ["play"])
page("volume", "ses düzeyi", "volume [DÜZEY | +N | -N]", "Ses düzeyini (0-100) gösterir ya da ayarlar.", [], ["volume 60", "volume +10"], ["play"])
page("keymap", "klavye düzeni", "keymap [tr|us]", "Türkçe Q ya da ABD düzenine geçer; argümansız geçerli düzeni yazar.", [], ["keymap us"], ["masaustu"])
page("calc", "hesap makinesi", "calc [İFADE]",
     "İşleçler + - * / % ^ ( ), sabitler pi e ans; işlevler sqrt abs floor ceil round sin cos tan ln log exp. İfade yoksa etkileşimli çalışır.",
     [], ["calc '2*(3+4)'", "calc 'sqrt(2)'"], [])

# ───────────────────────────── Geliştirme ─────────────────────────────
page("edit", "metin düzenleyici", "edit [DOSYA]",
     "Sözdizimi renklendirmeli tam ekran düzenleyici. Ctrl+S kaydet, Ctrl+Q çık, Ctrl+F bul, Ctrl+R değiştir, Ctrl+G satıra git, "
     "Ctrl+K kes, Ctrl+C kopyala, Ctrl+U yapıştır, Ctrl+Z geri al, Ctrl+Y yinele.", [], ["edit notlar.txt"], ["less"])
page("lua", "Lua 5.4 yorumlayıcısı", "lua [BETİK [ARG...]]", "Lua betiği çalıştırır; argümansız etkileşimli.", [], ["lua -e 'print(2^10)'"], ["luac", "tcc"])
page("luac", "Lua derleyicisi", "luac [-o ÇIKTI] DOSYA.lua", "Lua betiğini bayt koduna derler.", [], [], ["lua"])
page("tcc", "C derleyicisi (TinyCC)", "tcc [-o ÇIKTI] [-run] DOSYA.c...",
     "Larp üzerinde C derler: -o statik çalıştırılabilir üretir, -run bellekte çalıştırır. Başlıklar /usr/include ve /usr/lib/tcc'de.",
     [("-o", "çıktı dosyası"), ("-run", "derleyip hemen çalıştır")], ["tcc -o merhaba merhaba.c", "tcc -run deneme.c"], ["lua"])
page("ctest", "C kitaplığı testleri", "ctest", "liblarp-c'nin (stdio, string, malloc...) testlerini çalıştırır.", [], [], ["systest"])
page("merhaba", "örnek C programı", "merhaba", "C ile yazılmış, Larp'ın C kitaplığıyla derlenmiş örnek.", [], [], ["hello", "tcc"])
page("limine", "önyükleyici aracı", "limine bios-install DİSK", "Limine önyükleyicisini diske kurar (kur kullanır).", [], [], ["kur"])

# ───────────────────────────── Konular ─────────────────────────────
page("lsh", "Larp kabuğu", "lsh [BETİK [ARG...]]  |  lsh -c KOMUT",
     "Satır düzenleme (↑/↓ geçmiş, Tab tamamlama, Ctrl+A/E/U/K/W/L), boru hatları (|), yönlendirme (> >> < 2> 2>&1 &>), "
     "koşullu çalıştırma (&& ||), arka plan işleri (& Ctrl+Z fg bg jobs kill %1), değişkenler, joker karakterler (* ?) ve takma adlar. "
     "Betik dili için: yardim betik. Açılışta /etc/lshrc ve ~/.lshrc okunur.",
     [("-c KOMUT", "tek komut satırı çalıştır")], ["lsh ornek.sh bir iki", "lsh -c 'ls | wc -l'"], ["betik", "env"])
page("betik", "lsh betik dili", "",
     "Koşul: if KOMUT; then ...; elif KOMUT; then ...; else ...; fi\n"
     "Döngüler: while KOMUT; do ...; done   until KOMUT; do ...; done   for AD in SÖZCÜKLER; do ...; done\n"
     "Seçim: case SÖZCÜK in desen1|desen2) ...;; *) ...;; esac\n"
     "İşlev: ad() { ...; }  —  içinde $1 $2 ... $# \"$@\", local AD=değer, return KOD\n"
     "Genişletme: $AD ${AD} $(komut) `komut` $((1 + 2 * x)) ~ ve * ? jokerleri; tırnaksız genişletmeler boşluklardan bölünür\n"
     "Yerleşikler: read AD..., test / [ ], break N, continue N, shift N, export, unset, alias, source, true, false\n"
     "Etkileşimli kipte kapanmamış blokta '> ' devam istemi çıkar; Ctrl+C döngüyü keser. "
     "Boru hattındaki işlevler alt kabukta çalışır.",
     [], ["for f in *.txt; do wc -l $f; done", "kare() { echo $(( $1 * $1 )); }; kare 12", "seq 10 | while read n; do [ $((n % 3)) = 0 ] && echo $n; done"],
     ["lsh", "test"])
page("masaustu", "grafik masaüstü (masa)", "masa",
     "Pencereli masaüstü. Kısayollar: Super başlat menüsü, Ctrl+Alt+T terminal, Alt+Tab pencere değiştir, Alt+F4 kapat, "
     "Ctrl+Alt+Backspace oturumu kapat, Print Screen ekran görüntüsünü ~/Resimler'e PNG olarak kaydet, Super+L kilitle, "
     "Super+←/→ pencereyi ekranın yarısına, Super+↑ tamamına yasla (Super+↓ geri al; pencereyi ekran kenarına sürüklemek de yaslar), "
     "Ctrl+Alt+←/→ sanal masaüstü değiştir (dört masaüstü; Shift ile odaktaki pencereyi de götür; paneldeki kutulara tıklanabilir). "
     "Dosyalar'dan bir dosyayı sürükleyip Not Defteri, Resimler, Müzik ya da Terminal penceresine bırakmak onu orada açar "
     "(terminale yolunu yazar); başka bir Dosyalar penceresine bırakmak o klasöre kopyalar. "
     "Uygulamalar: Terminal, Dosyalar, Sistem İzleyici, Hesap Makinesi, Not Defteri (Ctrl+S kaydet, Ctrl+O aç, Ctrl+F bul, "
     "Ctrl+Z/Y geri al/yinele, Shift+ok ve fareyle seçim), Saat ve Takvim (paneldeki saate tıklayarak da açılır), "
     "Solucan ve Eşle (oyunlar), Resimler (PNG/JPEG/BMP görüntüleyici; ←/→ ile geçiş, 1:1 ve sığdır, duvar kâğıdı yapma), Müzik (WAV/FLAC; ~/Müzik ya da "
     "/usr/share/muzik; boşluk çal/duraklat, ←/→ 10 sn atla), Ayarlar, Larp Hakkında. Dosyalar resimleri, sesleri ve metinleri "
     "ilgili uygulamada açar. Pano: Ctrl+C/X/V (Not Defteri, metin kutuları); terminalde fareyle seçilen metin panoya kopyalanır, "
     "Ctrl+Shift+V ya da orta tık yapıştırır. "
     "Hazır duvar kâğıtları /usr/share/duvar altındadır. Ayarlar ~/.masa dosyasına yazılır.", [], ["masa"], ["lsh", "keymap", "resim"])
page("resim", "resim bilgisi ve PNG'ye dönüştürme", "resim DOSYA... | resim -o ÇIKTI.png [-b GENxYÜK] GİRDİ",
     "PNG (her renk türü, 1-16 bit, aralamalı), JPEG (temel ve aşamalı, Huffman) ve BMP okur. Argümanlarla biçimi ve boyutu yazar; "
     "-o ile resmi PNG olarak kaydeder.",
     [("-o DOSYA", "PNG olarak yaz"), ("-b GENxYÜK", "oranı koruyarak bu kutuya sığacak biçimde küçült")],
     ["resim /usr/share/duvar/*.jpg", "resim -o kucuk.png -b 320x200 /usr/share/duvar/sis.jpg"], ["masaustu"])
page("masa", "grafik masaüstü", "masa", "Bkz. yardim masaustu.", [], [], ["masaustu"])
page("bildir", "masaüstünde bildirim gösterir", "bildir MESAJ...",
     "İletiyi ~/.bildirimler dosyasına ekler; açık masaüstü her saniye okur ve sağ üst köşede birkaç saniye gösterir.",
     [], ["uzun-is ; bildir 'İş bitti'"], ["masaustu"])
page("dogrula", "kendi parolanı doğrular", "dogrula",
     "Standart girişten bir satır parola okur ve çağıran kullanıcının parolasıyla karşılaştırır (setuid kök; başka hesabın "
     "parolası denenemez, yanlışta 2 saniye bekler). Çıkış kodu 0 doğru, 1 yanlış. Masaüstünün kilit ekranı kullanır.",
     [], [], ["masaustu", "su"])
page("giris", "Larp'a giriş", "yardim KONU",
     "Larp, Rust ile sıfırdan yazılmış bir işletim sistemidir. Her komutun bir sayfası vardır: yardim ls. "
     "Konular: lsh (kabuk), betik (betik dili), masaustu (grafik arayüz). Bütün sayfalar: yardim. Arama: yardim -k sözcük.",
     [], ["yardim ls", "yardim -k disk"], ["lsh", "betik", "masaustu"])
page("yardim", "kılavuz sayfalarını gösterir", "yardim [KONU]  |  yardim -k SÖZCÜK",
     "Argümansız bütün sayfaları kısa açıklamalarıyla listeler. KONU bir komut adı ya da lsh, betik, masaustu, giris olabilir. "
     "Sayfalar /usr/share/man altındadır; terminalde less ile gösterilir.", [("-k SÖZCÜK", "sayfalarda ara")], ["yardim tar", "yardim -k ağ"], ["giris"])

ALIASES = {"mkfs.ext2": "mkfs", "mkfs.fat": "mkfs"}

def render(name, v):
    summary, usage, desc, opts, ex, see = v
    w = lambda t: "\n".join(textwrap.fill(p, 76, initial_indent="    ", subsequent_indent="    ") for p in t.split("\n"))
    out = [f"AD\n    {name} — {summary}\n"]
    if usage:
        out.append(f"KULLANIM\n    {usage}\n")
    if desc:
        out.append("AÇIKLAMA\n" + w(desc) + "\n")
    if opts:
        width = max(len(o) for o, _ in opts)
        out.append("SEÇENEKLER\n" + "\n".join(f"    {o:<{width}}  {d}" for o, d in opts) + "\n")
    if ex:
        out.append("ÖRNEKLER\n" + "\n".join(f"    {e}" for e in ex) + "\n")
    if see:
        out.append("BAKINIZ\n    " + ", ".join(see) + "\n")
    return "\n".join(out)

os.makedirs(OUT, exist_ok=True)
for f in os.listdir(OUT):
    if f.endswith(".txt"):
        os.remove(os.path.join(OUT, f))
for name, v in sorted(P.items()):
    with open(os.path.join(OUT, name + ".txt"), "w") as f:
        f.write(render(name, v))
for a, target in ALIASES.items():
    with open(os.path.join(OUT, a + ".txt"), "w") as f:
        f.write(f"AD\n    {a} — bkz. {target}\n\nBAKINIZ\n    {target}\n")
print(len(P) + len(ALIASES), "sayfa:", OUT)
