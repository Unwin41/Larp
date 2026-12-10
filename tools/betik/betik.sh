# lsh betik testi: çıktısı ana makinedeki bash ile karşılaştırılır.
x=5
if [ "$x" -gt 3 ]; then echo "büyük"; elif [ "$x" -eq 3 ]; then echo "eşit"; else echo "küçük"; fi
i=0
while [ $i -lt 3 ]; do
    echo "döngü $i"
    i=$((i + 1))
done
until [ $i -eq 0 ]; do i=$((i - 1)); done
echo "sonra: $i"
for meyve in elma armut "kiraz eriği"; do
    echo "meyve: $meyve"
done
for ((k = 0; k < 10; k += 3)); do printf '%d,' "$k"; done
echo
topla() {
    local s=0
    for n in "$@"; do s=$((s + n)); done
    echo "$s"
}
echo "toplam: $(topla 1 2 3 4)"
fakt() {
    if [ "$1" -le 1 ]; then echo 1; return; fi
    echo $(( $1 * $(fakt $(($1 - 1))) ))
}
echo "5! = $(fakt 5)"
case "dosya.txt" in
    *.rs) echo rust ;;
    *.txt|*.md) echo metin ;;
    *) echo bilinmiyor ;;
esac
yol=/usr/local/lib/libx.so.1
echo "${yol##*/} ${yol%/*} ${yol#/usr} ${yol%.*} ${#yol}"
ad=""
echo "${ad:-varsayılan} ${tanimsiz-yok} ${x:+var}"
: "${yeni:=atandı}"
echo "$yeni"
s="merhaba dunya merhaba"
echo "${s/merhaba/selam} | ${s//merhaba/selam} | ${s:8:5}"
echo $((2 ** 10)) $((17 % 5)) $((0x10 + 010)) $(( 3 > 2 && 1 )) $(( x > 4 ? 100 : 200 ))
liste="a b   c"
for p in $liste; do printf '[%s]' "$p"; done
echo
printf '[%s]\n' "$liste"
printf '%5s|%-5s|%05d|%x\n' ab cd 42 255
set -- bir iki üç
echo "$# $1 $3"
shift
echo "$@"
sayac=0
while true; do
    sayac=$((sayac + 1))
    [ $sayac -eq 2 ] && continue
    [ $sayac -ge 4 ] && break
    echo "sayaç $sayac"
done
cat <<SON
belge: x=$x
  girintili $(echo içeride)
SON
cat <<'SON'
ham: $x
SON
read a b <<< "bir iki üç"
echo "a=$a b=$b"
printf 'satır1\nsatır2\nsatır3\n' | while read -r satir; do echo "okunan: $satir"; done
{ echo grup1; echo grup2; } | while read g; do echo "g:$g"; done
( cd /; echo "alt kabuk: $(pwd)" )
[ -d / ] && echo "kök dizin var"
[ ! -e /yok/boyle ] && echo "yok"
test "abc" = "abc" -a 1 -lt 2 && echo "test tamam"
f=0
false || f=1
echo "f=$f"
! false && echo "değil"
n=$(echo "  boşluklu  ")
echo "[$n]"
echo 'tek "tırnak"' "çift 'tırnak'" \$kaçış
v=$( for q in 1 2 3; do echo -n "$q"; done )
echo "v=$v"
echo son
