/* TinyCC yapılandırması: Larp üzerinde çalışan, Larp için kod üreten derleyici. */
#define TCC_VERSION "0.9.28rc"
#define TCC_TARGET_X86_64 1
#define CONFIG_TCC_STATIC 1        /* tcc'nin kendisi dlopen kullanmaz */
#define CONFIG_TCC_SEMLOCK 0
#define CONFIG_TCC_BACKTRACE 0
#define CONFIG_TCC_BCHECK 0
#define CONFIG_TCC_PREDEFS 0       /* tccdefs.h çalışma anında okunur */
#define CONFIG_TCCDIR "/usr/lib/tcc"
#define CONFIG_TCC_SYSINCLUDEPATHS "{B}/include:/usr/include"
#define CONFIG_TCC_LIBPATHS "{B}:/usr/lib"
#define CONFIG_TCC_CRTPREFIX "/usr/lib"
#define CONFIG_TCC_ELFINTERP "-"
/* Larp'ta dinamik bağlayıcı yok: çıktılar her zaman statik */
#define CONFIG_TCC_SWITCHES "-static -D__larp__=1"
