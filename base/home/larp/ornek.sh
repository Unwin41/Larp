# Örnek lsh betiği: lsh ornek.sh [AD...]
echo "Merhaba $USER, bugün: $(date)"

# İşlev, yerel değişken ve aritmetik
kare() {
    local n=$1
    echo $((n * n))
}
for i in 1 2 3; do
    echo "$i'in karesi $(kare $i)"
done

# Koşul ve case
dosyalar=$(ls | wc -l)
if [ $((dosyalar)) -gt 3 ]; then
    echo "Ev dizininde $((dosyalar)) öğe var"
else
    echo "Ev dizini neredeyse boş"
fi
for f in *; do
    case $f in
        *.txt) echo "metin: $f" ;;
        *.sh)  echo "betik: $f" ;;
        *)     echo "diğer: $f" ;;
    esac
done

# Betiğe verilen argümanlar
if [ $# -gt 0 ]; then
    echo "$# argüman: $@"
fi
test -d /mnt && echo "/mnt dizini var" || echo "/mnt yok"
