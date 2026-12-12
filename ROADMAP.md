# Relink — Yol Haritası

Bu dosya projede şu an neyin hazır olduğunu ve geriye ne kaldığını tutar. Bir iş
bittiğinde ilgili satırı "Hazır olanlar" bölümüne taşıyın.

## Hazır olanlar

- **Bağlantılar:** ekleme, düzenleme, silme (onay penceresiyle), sağ tık menüsü,
  `connections.json` dosyasına kaydetme.
- **Veritabanları:** SQLite ve PostgreSQL. Postgres şifreleri macOS Keychain'de duruyor.
- **Bağlantı havuzu:** her bağlantı ilk kullanımda açılıp açık tutuluyor, sonraki işlemler
  onu kullanıyor. Bağlantı koparsa bir kez kendiliğinden yeniden bağlanılıyor. Bağlantı
  düzenlenince ya da silinince kapatılıyor.
- **TLS/SSL (Postgres):** Kapalı / Tercih et / Zorunlu / Doğrula modları; macOS'un kendi
  TLS altyapısıyla. "Bağlantıyı test et" bağlantının gerçekten şifreli olup olmadığını da söylüyor.
- **Nesne ağacı:** Tables / Views / Indexes / Triggers klasörleri, ilk açılışta
  yükleniyor, SVG ikonlu.
- **Sekmeler:** her tablo ve her SQL editörü kendi sekmesinde açılıyor.
- **Veri grid'i:** `uniform_list` ile virtualize edilmiş. Kaydırma çubukları, sütun
  genişletme, hücre seçimi ve Cmd+C ile kopyalama var. En fazla 10.000 satır okunuyor.
- **SQL editörü:** satır numaraları, SQL vurgulama, ⌘↵ ile seçimi ya da imleçteki
  ifadeyi çalıştırma. Sonuç ya satırlar, ya etkilenen satır sayısı, ya da hata olarak
  geliyor.
- **Arayüz:** kendi yazdığımız text input (IME ve şifre modu dahil), dialog ve tema
  (`theme.rs`).

## Kalanlar

### 1. Veritabanı bağlantısı
- [ ] **Kendi sertifika otoritesini (CA) seçmek.** "Doğrula" modu yalnızca macOS'un
  güvendiği sertifikaları kabul ediyor; şirket içi bir CA dosyası seçilemiyor.
- [ ] İstemci sertifikasıyla kimlik doğrulama (mTLS).
- [ ] **MySQL sürücüsü.** `DbDriver` trait'i hazır.
- [ ] **Uzun süren sorguyu iptal etmek.**
- [ ] **İşlem (transaction) kontrolü:** otomatik commit kapatma, commit ve rollback düğmeleri.

### 2. Nesne ağacı
- [ ] **Postgres'te şema klasörleri** (`public`, `sales`...). Şu an `public` dışındaki
  nesneler `şema.ad` olarak görünüyor.
- [ ] **Postgres'e özgü klasörler:** Sequences, Functions, Data Types.
- [ ] **Tablonun altında yapısı:** Columns / Indexes / Foreign Keys / Constraints.
- [ ] Klasörü **yenilemek** (veritabanı değiştikten sonra listeyi tekrar yüklemek).
- [ ] Bağlantı satırında **gecikme rozeti** (`<1 ms`).
- [ ] Ağaçta **arama/filtre**.

### 3. SQL editörü
- [ ] **Geri al / yinele** (Cmd+Z / Cmd+Shift+Z).
- [ ] **Otomatik tamamlama:** tablo ve sütun adları.
- [ ] Editör ile sonuç alanı arasındaki **sınırı sürüklemek**.
- [ ] Uzun satırlarda **yatay kaydırma**.
- [ ] Çok satırlı `/* */` yorumlarını ve string'leri vurgulamak.
- [ ] **Sorgu geçmişi**, ve editördeki metnin uygulama kapanınca kaybolmaması.
- [ ] Birden çok ifadeyi tek seferde çalıştırmak (script modu).

### 4. Veri grid'i
- [ ] Başlığa tıklayınca **sıralama**, ve basit **filtre** (WHERE).
- [ ] 10.000 satırdan sonrasını **sayfa sayfa yüklemek**.
- [ ] **Hücre düzenleme** ve kaydetme. Satırı birincil anahtarla güvenle bulmak gerekiyor.
- [ ] Çoklu hücre/satır seçimi.
- [ ] Sonucu **CSV / JSON olarak dışa aktarmak**.
- [ ] Tablo sekmesinde **Veri / Yapı** alt sekmeleri.

### 5. Uygulama
- [ ] **Menü çubuğu ve kısayollar:** Cmd+T yeni sorgu, Cmd+W sekme kapat, Cmd+Q çıkış.
- [ ] Dialog'da **Enter ile kaydetme, Esc ile kapatma, Tab ile alanlar arası geçiş**.
- [ ] Pencere boyutunu, açık sekmeleri ve sidebar genişliğini **hatırlamak**.
- [ ] Sidebar genişliğini **sürükleyerek değiştirmek**.
- [ ] **`.app` paketi ve ikon.** İmzalı bir paket, Keychain izninin her derlemede
  yeniden sorulmasını da önler.
- [ ] Projeye **LICENSE** dosyası eklemek.

## Bilinen sorunlar

- Bir bağlantı aynı anda tek bir iş yapabiliyor: uzun süren bir sorgu çalışırken aynı
  bağlantının klasörlerini açmak, sorgu bitene kadar bekler.
- Postgres'te `public` şemasında adında nokta (`.`) olan bir tablo varsa, tablo açılırken
  ad yanlış ayrılır.
- Postgres'te tanınmayan tipler (`int4range`, diziler...) `<tip_adı>` olarak gösteriliyor.
- İmzasız geliştirme sürümünde macOS, yeniden derlemeden sonra Keychain iznini tekrar
  sorabilir.
- Grid'deki sütun genişlikleri karakter sayısına göre tahmin ediliyor, gerçek metin
  genişliği ölçülmüyor.

## Test ortamı

Postgres denemeleri için geçici bir konteyner kullanılıyor:

```bash
docker run -d --name relink-pg-test -e POSTGRES_PASSWORD=relink-test \
  -e POSTGRES_DB=relink -p 55432:5432 postgres:16
```

Bağlantı bilgileri: `localhost:55432`, veritabanı `relink`, kullanıcı `postgres`,
şifre `relink-test`.

SSL'i açık ikinci bir sunucu (kendinden imzalı sertifikayla), port 55433:

```bash
docker run -d --name relink-pg-ssl -e POSTGRES_PASSWORD=relink-test \
  -e POSTGRES_DB=relink -p 55433:5432 postgres:16 \
  -c ssl=on -c ssl_cert_file=/etc/ssl/certs/ssl-cert-snakeoil.pem \
  -c ssl_key_file=/etc/ssl/private/ssl-cert-snakeoil.key
```

Kaldırmak için:

```bash
docker rm -f relink-pg-test relink-pg-ssl
```
