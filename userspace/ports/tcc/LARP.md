# TinyCC 0.9.28rc (Larp taşıması)

Kaynak: https://repo.or.cz/tinycc.git (anlık görüntü 79ba990). Lisans: GNU
LGPL 2.1 (`COPYING`). Yalnızca x86_64 için gereken dosyalar alındı; kaynak
kodunda değişiklik yok.

- `larp/config.h`: yapılandırma (configure çıktısının yerine). Çıktılar her
  zaman statik bağlanır (`CONFIG_TCC_SWITCHES "-static"`), çünkü Larp'ta
  dinamik bağlayıcı yoktur; `__larp__` tanımlıdır.
- `larp/crt1.c`, `larp/empty.c`: /usr/lib altındaki crt1.o, crti.o, crtn.o.
- `lib/`: libtcc1.a (tcc'nin çalışma zamanı yardımcıları) clang ile derlenir.

Larp üzerinde dosyalar:

    /bin/tcc
    /usr/lib/tcc/include/   tcc'nin kendi başlıkları (stdarg.h, stddef.h, ...)
    /usr/lib/tcc/libtcc1.a
    /usr/lib/crt1.o crti.o crtn.o libc.a
    /usr/include/           Larp C kütüphanesinin başlıkları
