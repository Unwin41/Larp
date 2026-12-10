# Lua 5.4.7 (Larp taşıması)

Kaynak: https://www.lua.org/ftp/lua-5.4.7.tar.gz
(sha256 9fbf5e28ef86c69858f6d3d34eccc32e911c1a28b4120ff3e84aaa70cfbf1e30),
`src/` dizini değiştirilmeden alındı. Lisans: MIT (`LICENSE`).

Larp libc ile `LUA_USE_POSIX` tanımlı derlenir (popen, mkstemp, isatty,
fseeko, gmtime_r). `dlopen` olmadığından C modülleri yüklenemez; saf Lua
modülleri `package.path` ile çalışır.
