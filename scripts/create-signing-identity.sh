#!/usr/bin/env bash
# Bir kez çalıştırılır: "relink Local Signing" adlı kendinden imzalı bir kod imzalama
# sertifikası oluşturup giriş Keychain'ine ekler. scripts/bundle.sh bunu bulup kullanır.
# Bu sertifika yalnızca bu Mac içindir (dağıtım için Apple Developer ID gerekir).
set -euo pipefail

NAME="relink Local Signing"
if security find-certificate -c "$NAME" >/dev/null 2>&1; then
  echo "\"$NAME\" zaten var."
  exit 0
fi
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
PASS="$(openssl rand -hex 16)"
cat > "$WORK/cert.cnf" <<CNF
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $NAME
[ext]
basicConstraints = critical,CA:false
keyUsage = critical,digitalSignature
extendedKeyUsage = critical,codeSigning
CNF
openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -keyout "$WORK/key.pem" -out "$WORK/cert.pem" -config "$WORK/cert.cnf" 2>/dev/null
openssl pkcs12 -export -legacy -inkey "$WORK/key.pem" -in "$WORK/cert.pem" -name "$NAME" -out "$WORK/id.p12" -passout "pass:$PASS" 2>/dev/null
# -T /usr/bin/codesign: codesign anahtarı her seferinde izin sormadan kullanabilsin.
security import "$WORK/id.p12" -k "$HOME/Library/Keychains/login.keychain-db" -P "$PASS" -T /usr/bin/codesign
echo "✓ \"$NAME\" eklendi."
