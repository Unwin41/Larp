# Örnek lsh betiği: lsh ornek.sh
echo "Merhaba $USER! Bugün:"
date
echo
echo "En çok bellek kullanan süreçler:"
ps | sort -n -k5 -r | head -n 3
test -d /mnt && echo "/mnt dizini var" || echo "/mnt yok"
echo "Bitti (çıkış kodu $?)"
