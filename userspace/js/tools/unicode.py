# src/unicode.bin: kanonik ve uyumluluk ayrıştırmaları, birleşim sınıfları
# Kullanım (userspace dizininden): python3 js/tools/unicode.py
import unicodedata as u, struct
canon=[];compat=[];ccc=[]
excl=set()
for c in range(0x110000):
    if 0xD800<=c<0xE000 or 0xAC00<=c<=0xD7A3: continue
    ch=chr(c); d=u.decomposition(ch)
    if d:
        if d[0]=='<': compat.append((c,[int(x,16) for x in d.split('>')[1].split()]))
        else:
            p=[int(x,16) for x in d.split()]
            canon.append((c,p, u.normalize('NFC',ch)==ch and len(p)==2))
    k=u.combining(ch)
    if k: ccc.append((c,k))
# aralıklar
r=[]
for c,k in ccc:
    if r and r[-1][1]==c-1 and r[-1][2]==k: r[-1][1]=c
    else: r.append([c,c,k])
print(len(canon),len(compat),len(ccc),len(r))
def v(x): # değişken uzunluk
    o=b''
    while x>127: o+=bytes([x&127|128]); x>>=7
    return o+bytes([x])
out=b''
def table(l,f):
    global out
    out+=v(len(l)); prev=0
    for e in l:
        out+=v(e[0]-prev); prev=e[0]; out+=f(e)
table(canon,lambda e:v((len(e[1])-1)*2+e[2])+b''.join(map(v,e[1])))
table(compat,lambda e:v(len(e[1]))+b''.join(map(v,e[1])))
table(r,lambda e:v(e[1]-e[0])+v(e[2]))
open('js/src/unicode.bin','wb').write(out); print(len(out))
