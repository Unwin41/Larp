-- Larp üzerinde Lua 5.4 denemesi: dilin ve standart kütüphanelerin
-- C kütüphanesiyle birlikte çalıştığını denetler.
local ok, fail = 0, 0
local function check(name, cond)
  if cond then ok = ok + 1 else fail = fail + 1; print("  [HATA] " .. name) end
end

-- Sayılar ve biçimlendirme (printf/strtod yolları)
check("tamsayı bölme", 7 // 2 == 3 and -7 // 2 == -4 and 7 % -3 == -2)
check("kayan nokta", 0.1 + 0.2 ~= 0.3 and math.abs(0.1 + 0.2 - 0.3) < 1e-15)
check("tostring", tostring(1/3) == "0.33333333333333" and tostring(1e100) == "1e+100" and tostring(2^63) == "9.2233720368548e+18")
check("tonumber", tonumber("0x10") == 16 and tonumber("  1e3 ") == 1000.0 and tonumber("z", 36) == 35 and tonumber("abc") == nil)
check("string.format", string.format("%5.2f|%-4d|%x|%q", 3.14159, 7, 255, "a\nb") == " 3.14|7   |ff|\"a\\\nb\"")
check("%a", string.format("%a", 1.0) == "0x1p+0")
check("math", math.floor(-2.5) == -3 and math.max(3, 9, 1) == 9 and math.type(1) == "integer" and math.type(1.0) == "float")
check("math.sin/sqrt", math.abs(math.sin(math.pi / 2) - 1) < 1e-15 and math.sqrt(16) == 4.0)
check("tamsayı taşması sarmalar", math.maxinteger + 1 == math.mininteger)

-- Dizgiler ve kalıplar
local s = "Merhaba Larp, merhaba dünya"
check("string.find/gsub", s:find("Larp") == 9 and select(2, s:gsub("[Mm]erhaba", "selam")) == 2)
check("gmatch", (function() local n = 0; for w in s:gmatch("%a+") do n = n + 1 end; return n end)() == 5) -- "ü" harf değil (C yerel ayarı)
check("string.rep/sub/upper", ("ab"):rep(3, "-") == "ab-ab-ab" and s:sub(-6) == "dünya" and ("larp"):upper() == "LARP")
check("utf8", utf8.len("dünya") == 5 and utf8.char(287) == "ğ")
check("string.pack", string.unpack("<i4", string.pack("<i4", -2)) == -2)

-- Tablolar, kapanışlar, eşyordamlar, metatablolar
local t = {}
for i = 1, 1000 do t[i] = (i * 7919) % 1000 end
table.sort(t)
local sorted = true
for i = 2, #t do sorted = sorted and t[i - 1] <= t[i] end
check("table.sort 1000", sorted)
check("table.concat", table.concat({1, 2, 3}, ",") == "1,2,3")
local function counter() local n = 0; return function() n = n + 1; return n end end
local c = counter(); c(); c()
check("kapanış", c() == 3)
local co = coroutine.wrap(function(a) local b = coroutine.yield(a + 1); return b * 2 end)
check("eşyordam", co(1) == 2 and co(5) == 10)
local V = setmetatable({}, {__add = function(a, b) return a.x + b.x end, __index = function() return 42 end})
V.x = 1
check("metatablo", V + V == 2 and V.yok == 42)

-- Hatalar (setjmp/longjmp)
local okp, err = pcall(function() error({kod = 7}) end)
check("pcall/error", not okp and err.kod == 7)
check("error mesajı", select(2, pcall(error, "x", 0)) == "x")
local depth = 0
local function deep() depth = depth + 1; return deep() + 1 end
check("yığın taşması yakalanır", not pcall(deep) and depth > 1000)

-- Çöp toplayıcı
local before = collectgarbage("count")
for _ = 1, 100 do local x = {} for j = 1, 100 do x[j] = tostring(j) end end
collectgarbage()
check("çöp toplayıcı", collectgarbage("count") < before + 200)

-- Dosyalar ve işletim sistemi
local path = os.tmpname()
local f = assert(io.open(path, "w"))
f:write("bir\n", 2, "\n", 3.5, "\n")
f:close()
local lines = {}
for l in io.lines(path) do lines[#lines + 1] = l end
check("io.open/lines", #lines == 3 and lines[1] == "bir" and lines[3] == "3.5")
f = io.open(path)
check("io.read sayı", f:read("l") == "bir" and f:read("n") == 2 and f:read("n") == 3.5)
f:seek("set", 0)
check("io.seek", f:read(3) == "bir")
f:close()
check("os.remove", os.remove(path) and not io.open(path))
check("os.time/date", os.date("!%Y-%m-%d %H:%M:%S", 0) == "1970-01-01 00:00:00" and os.time() > 1577836800)
check("os.time tablo", os.time({year = 2024, month = 3, day = 1, hour = 12}) - os.time({year = 2024, month = 2, day = 29, hour = 12}) == 86400)
check("os.clock", type(os.clock()) == "number")
check("os.getenv", os.getenv("PATH") ~= nil)
local p = io.popen("echo popen-çalışıyor")
check("io.popen", p and p:read("l") == "popen-çalışıyor")
if p then p:close() end
local okx, how, code = os.execute("exit 5")
check("os.execute", okx == nil and how == "exit" and code == 5)
check("load", load("return 6 * 7")() == 42)
check("string.dump + load", load(string.dump(function() return "ikili" end))() == "ikili")

print(string.format("%d test: %d başarılı, %d başarısız", ok + fail, ok, fail))
if fail == 0 then print("LUA TAMAM") end
