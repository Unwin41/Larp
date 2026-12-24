# Metin araçları sınaması: sed, diff, tr, cut, xargs, gzip, tar.
# Beklenen çıktı (araclar.beklenen) aynı betiğin GNU araçlarıyla bash'te
# çalıştırılmasından üretilir; Larp'ta lsh ile aynı çıktı beklenir.

T=/tmp/araclar
rm -rf $T
mkdir -p $T
cd $T

printf 'elma 3\narmut 12\nkiraz 7\n# yorum\nerik 30\n' > meyve.txt

echo "== sed"
sed 's/a/A/' meyve.txt
sed -n '/^#/!p' meyve.txt | sed 's/[0-9][0-9]*/<&>/g'
sed -E 's/([a-z]+) ([0-9]+)/\2=\1/' meyve.txt
sed '2,3d' meyve.txt
sed -n '$p' meyve.txt
sed -n '2~2p' meyve.txt
sed '/kiraz/,$s/^/> /' meyve.txt
sed '1i\
BAŞLIK' meyve.txt | sed -n '1,2p'
sed '$a SON' meyve.txt | sed -n '$p'
sed '/armut/c\
DEĞİŞTİ' meyve.txt
sed -n '/armut/{n;p}' meyve.txt
sed = meyve.txt | sed 'N;s/\n/: /'
sed '$!N;s/\n/ + /' meyve.txt
sed -n 'H;${x;s/\n/,/g;s/^,//;p}' meyve.txt
echo "merhaba dünya" | sed 's/\(merhaba\) \(dünya\)/\2 \1/'
echo "aaa bbb aaa" | sed 's/aaa/X/2'
echo "Larp ISLETIM" | sed 's/isletim/sistemi/I'
echo "abc" | sed 'y/abc/xyz/'
echo "a.b.c" | sed 's/\./-/g'
printf 'x\ny\nz\n' | sed -n '2q;p'
echo "yol/bir/iki" | sed 's|/|::|g'
printf 'bir\niki\n\n\nüç\n' | sed '/^$/d'
echo "sayı 42 ve 7" | sed -E 's/[0-9]+/(&)/g'
echo "döngü" | sed ':a;s/ö/o/;ta'
cp meyve.txt yerinde.txt
sed -i 's/elma/ELMA/' yerinde.txt
head -n 1 yerinde.txt

echo "== tr"
echo "Merhaba Dunya" | tr 'a-z' 'A-Z'
echo "çok   boşluk   var" | tr -s ' '
echo "a1b2c3" | tr -d '0-9'
echo "a1b2c3" | tr -cd '0-9'
echo "x:y:z" | tr ':' '\n'

echo "== cut"
printf 'a,b,c\n1,2,3\n' | cut -d, -f2
printf 'a,b,c\n1,2,3\n' | cut -d, -f1,3
echo "abcdef" | cut -c2-4
printf 'ad:x:1000\nkök:x:0\n' | cut -d: -f1,3 --output-delimiter=' '

echo "== xargs"
printf 'bir\niki\nüç\n' | xargs echo
printf 'bir\niki\nüç\n' | xargs -n 1 echo öğe
printf 'a\nb\n' | xargs -I {} echo "<{}>"
printf 'a b c d e\n' | xargs -n 2

echo "== diff"
printf 'bir\niki\nüç\ndört\nbeş\n' > a.txt
printf 'bir\nİKİ\nüç\nbeş\naltı\n' > b.txt
diff a.txt b.txt
echo "kod $?"
diff -u a.txt b.txt | sed 1,2d
diff a.txt a.txt
echo "kod $?"
diff -q a.txt b.txt > /dev/null
echo "q kod $?"
printf 'x\ny\n' > c.txt
printf 'w\nx\ny\n' > d.txt
diff c.txt d.txt
echo ABC > i1.txt
echo abc > i2.txt
diff -i i1.txt i2.txt && echo "harf farkı yok sayıldı"
printf 'a  b\n' > e1.txt
printf 'a b\n' > e2.txt
diff -b e1.txt e2.txt && echo "boşluk farkı yok sayıldı"
seq 1 30 > s1.txt
seq 1 30 | sed 's/^15$/on beş/' > s2.txt
diff -U 2 s1.txt s2.txt | sed 1,2d

echo "== gzip"
seq 1 2000 > sayilar.txt
gzip -k sayilar.txt
echo sayilar.txt*
gzip -t sayilar.txt.gz && echo "sınama tamam"
gzip -dc sayilar.txt.gz | diff - sayilar.txt && echo "aynı"
rm sayilar.txt
gunzip sayilar.txt.gz
echo sayilar.txt*
tail -n 1 sayilar.txt
echo "akış verisi" | gzip | gzip -d
zcat < /dev/null 2>/dev/null; echo "boş girdi kodu $?"

echo "== tar"
mkdir -p ağaç/alt/derin
echo "birinci" > ağaç/bir.txt
echo "ikinci" > ağaç/alt/iki.txt
echo "derindeki" > ağaç/alt/derin/üç.txt
ln -s bir.txt ağaç/bağ
tar -cf arşiv.tar ağaç
tar -tf arşiv.tar | sort
tar -czf arşiv.tar.gz ağaç
mkdir çıkış
tar -xzf arşiv.tar.gz -C çıkış
cat çıkış/ağaç/alt/derin/üç.txt
cat çıkış/ağaç/bağ
diff -r ağaç çıkış/ağaç && echo "ağaçlar aynı"
tar -xOf arşiv.tar ağaç/alt/iki.txt
mkdir soyulmuş
tar -xf arşiv.tar -C soyulmuş --strip-components=1
echo soyulmuş/*
tar -cf - ağaç/bir.txt | tar -tf -
echo "== bitti"
