#!/bin/bash
# Larp TLS 1.3 istemcisini OpenSSL sunucusuna karşı dener.
# Gerekenler: openssl, python3 + cryptography. Kullanım: tools/kripto-tls.sh
set -u
cd "$(dirname "$0")/hosttest"
cargo build -q --bin tls-dene --target "$(rustc -vV | sed -n 's/^host: //p')" || exit 1
KT=$(ls -t target/*/debug/tls-dene | head -1)
D=$(mktemp -d)
trap 'rm -rf "$D"' EXIT
python3 data/tls-mkcerts.py "$D" || exit 1
port=$((24000 + RANDOM % 4000))
fail=0
one() { # etiket önek takım grup ad kök beklenen
  local label=$1 pre=$2 cs=$3 grp=$4 host=$5 root=$6 want=$7
  port=$((port+1))
  local chain=()
  [ -f "$D/$pre.inter.pem" ] && chain=(-cert_chain "$D/$pre.inter.pem")
  openssl s_server -quiet -accept $port -cert "$D/$pre.leaf.pem" "${chain[@]}" -key "$D/$pre.key.pem" \
    -tls1_3 -ciphersuites "$cs" -groups "$grp" -www >/dev/null 2>&1 &
  local pid=$!
  sleep 0.4
  local out; out=$(timeout 20 "$KT" 127.0.0.1:$port "$host" "$D/$root.root.pem" 2>/dev/null | head -1)
  kill $pid 2>/dev/null; wait $pid 2>/dev/null
  if [[ "$out" == $want* ]]; then echo "geçti  $label"; else echo "KALDI  $label: $out"; fail=1; fi
}
cp "$D/old.chain.pem" "$D/old.leaf.pem"
for pre in rsa-p384-rsa p384-p256-p256 rsa-rsa-p384; do
  for cs in TLS_AES_128_GCM_SHA256 TLS_AES_256_GCM_SHA384 TLS_CHACHA20_POLY1305_SHA256; do
    one "$pre $cs X25519" $pre $cs X25519 larp.test $pre TAMAM
  done
  one "$pre P-256 (HelloRetryRequest)" $pre TLS_AES_128_GCM_SHA256 P-256 a.larp.test $pre TAMAM
done
one "IP adresi (SAN)" p384-p256-p256 TLS_AES_128_GCM_SHA256 X25519 10.0.2.2 p384-p256-p256 TAMAM
one "yanlış ad reddedilir" rsa-p384-rsa TLS_AES_128_GCM_SHA256 X25519 baska.ornek rsa-p384-rsa HATA
one "joker yalnız bir etiket" rsa-p384-rsa TLS_AES_128_GCM_SHA256 X25519 a.b.larp.test rsa-p384-rsa HATA
one "güvenilmeyen kök reddedilir" rsa-p384-rsa TLS_AES_128_GCM_SHA256 X25519 larp.test p384-p256-p256 HATA
one "süresi dolmuş reddedilir" old TLS_AES_128_GCM_SHA256 X25519 larp.test old HATA
exit $fail
