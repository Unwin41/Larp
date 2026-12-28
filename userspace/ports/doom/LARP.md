# Crispy Doom 7.2.0 (Larp taşıması)

Kaynak: https://github.com/fabiangreffrath/crispy-doom, `crispy-doom-7.2.0`
(commit ef958270c096c65507110b76fd7a289faf917ebb).
Lisans: GNU GPL 2 ya da sonrası (`COPYING.md`). Larp'ın geri kalanı MIT
lisanslıdır; DOOM ayrı bir programdır, Larp'ın kodu ona bağlanmaz.

Oyun içeriği [Freedoom](https://freedoom.github.io) 0.13.0'dır (BSD-3-Clause).
Depoda durmaz: derlemede indirilir, SHA-256 özeti denetlenir ve lisansıyla
birlikte `/usr/share/games/doom` altına kurulur. id Software'in ticari oyun
dosyaları Larp'la dağıtılmaz.

## Dizinler

| Dizin | İçerik |
|---|---|
| `src/`, `src/doom/`, `src/setup/`, `opl/`, `textscreen/` | özgün kaynak; yalnızca DOOM (Heretic, Hexen, Strife alınmadı) |
| `larp/` | Larp katmanı |

## Larp katmanı

Crispy Doom normalde SDL2 kullanır. Larp'ta SDL yoktur; onun yerine:

- `<larp/pencere.h>` (Larp C kütüphanesi): masaüstünde pencere, konsolda tam
  ekran; klavye, yakalanmış fare, ses, saat. Her C programı kullanabilir,
  küçük örneği `/usr/share/c/plazma.c`.
- `larp/SDL.h`, `larp_sdl.c`: kaynağın kullandığı küçük SDL alt kümesi (olaylar,
  ses, iş parçacığı, kilit) `pencere.h` üzerinde.
- `src/i_video.c`: baştan yazıldı. 8 bitlik görüntü paletle ölçeklenip pencere
  yüzeyine yazılır; saniyede en çok 60 kare.
- `textscreen/txt_larp.c`: ayar aracı ve ağ oyunu bekleme ekranı.
- `larp_secici.c`: argümansız `doom` için oyun seçimi.
- `larp_msgbox.c`: başlatma hatalarını pencerede gösterir.
- `w_file_larp.c`: WAD okuma.

`doom`, `doom-ayar` ve oyun dosyaları ISO'da ayrı bir arşivdedir
(`oyunlar.tar`); açılış menüsündeki "az bellek" seçeneği onu yüklemez.

Müzik, kaynakla gelen OPL (Yamaha YMF262) öykünmesiyle çalınır. Ağ oyunu Larp'ın
UDP soketlerini kullanır.

## Kaynaktaki değişiklikler

Değişen yerler `LARP_PORT` ile ya da `[larp]` notuyla işaretlidir. Başlıcaları:
varsayılanlar (pencere boyutu, Türkçe klavye, akıcı kare hızı), ayar aracından
Larp'ta karşılığı olmayan seçeneklerin çıkarılması, ekran görüntülerinin
`~/Resimler`'e yazılması. Oyun sunucusu, `-publicserver` verilmedikçe
internetteki sunucu listesine kaydolmaz.

## Deneme

`larp/test/pencere_host.c`, `pencere.h`'nin Linux'ta penceresiz çalışan
karşılığıdır; oyun onunla ASan/UBSan altında derlenip denenebilir. Larp içindeki
testler `tools/test.py`'de: `doom`, `doom-ağ`.
