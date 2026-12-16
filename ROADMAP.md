# Relink — Yol Haritası

Bu dosya projede şu an neyin hazır olduğunu ve geriye ne kaldığını tutar. Bir iş
bittiğinde ilgili satırı "Hazır olanlar" bölümüne taşıyın.

## Hazır olanlar

- **Bağlantılar:** ekleme, düzenleme, silme (onay penceresiyle), sağ tık menüsü,
  `connections.json` dosyasına kaydetme.
- **Veritabanları:** SQLite, PostgreSQL, MySQL ve SQL Server. Sunucu şifreleri macOS Keychain'de duruyor.
  MySQL'de veritabanı alanı boş bırakılırsa tüm veritabanları ağaçta şema olarak görünür.
- **Bağlantı havuzu:** her bağlantı ilk kullanımda açılıp açık tutuluyor, sonraki işlemler
  onu kullanıyor. Bağlantı koparsa bir kez kendiliğinden yeniden bağlanılıyor. Bağlantı
  düzenlenince ya da silinince kapatılıyor.
- **SQL Server:** `tiberius` ile (ODBC gerekmez). Giriş: SQL Server kullanıcısı, Windows
  hesabı (`ALAN\kullanıcı`, NTLM) ya da açık oturum (macOS'ta Kerberos bileti, Windows'ta
  SSPI). Sunucu: `ad`, `ad\ORNEK` (port SQL Server Browser'dan sorulur), `ad,port`. SSH
  tünelinde sertifika ve Kerberos gerçek sunucu adıyla doğrulanır. Bir batch'in bütün
  sonuçları ayrı sekmelerde. Katalog, DDL,
  düzenleme, işlem, kaydırdıkça yükleme ve bağlantıyı koparmayan iptal. `GO` satırları
  batch'leri ayırır; `DECLARE`, `BEGIN ... END` ya da prosedür tanımı içeren batch bölünmez.
  Salt okunur bağlantıda her ifade sonunda geri alınan bir işlemde çalışır. TLS `rustls` ile
  (macOS'unki SQL Server'la çalışmıyor). `vendor/tiberius`: iptal yaması (PATCHES.md).
- **TLS/SSL (Postgres ve MySQL):** Kapalı / Tercih et / Zorunlu / Doğrula modları; macOS'un kendi
  TLS altyapısıyla. "Bağlantıyı test et" bağlantının gerçekten şifreli olup olmadığını da söylüyor.
- **Nesne ağacı:** bağlantı → şema → Tables / Views / Indexes / Triggers. Şemalar ve
  klasörler ilk açılışta yükleniyor. Postgres'te `public`, `sales`...; SQLite'ta `main`
  (tek şema kendiliğinden açık gelir). SVG ikonlu.
- **Tablo yapısı:** tabloya tek tıkla altında Columns (tip, NOT NULL, birincil anahtar),
  Indexes (sütunlar, unique) ve Foreign Keys (hangi tabloya bağlandığı) açılır.
  Çift tık tablonun verisini sekmede açar.
- **Sekmeler:** her tablo ve her SQL editörü kendi sekmesinde açılıyor.
- **Sıralama ve filtre (tablo sekmesi):** başlığa tıklayınca artan → azalan → sırasız;
  üstteki `WHERE` kutusu Enter ile uygulanır. Sorgu sunucuda çalışır (tablonun tamamı
  sıralanır); yenile düğmesi, süre ve hatada çalıştırılan SQL gösterilir. Yeniden
  yüklemede ayarlanmış sütun genişlikleri korunur.
- **Veri düzenleme (tablo sekmesi):** hücreye çift tık ya da Enter ile düzenleme
  (Enter kabul, Esc vazgeç), "+ Satır", "Satırı sil", "NULL yap". Değişiklikler renkle
  işaretlenir ve "Kaydet" ile tek transaction'da yazılır; biri bile başarısız olursa
  hiçbiri kaydedilmez ve değişiklikler ekranda kalır. Satırlar birincil anahtarla
  bulunur; anahtarsız tablolarda düzenleme kapalı. Bekleyen değişiklik varken yenileme,
  sıralama ve filtre engellenir.
- **Büyük değer düzenleyici:** çok satırlı ya da uzun (120+ karakter) değere çift tık,
  veya ⇧↵ / "Düzenleyicide aç" ile açılır. Satır numaralı editör, yatay kaydırma, geri
  al / yinele, NULL seçeneği (yazınca kalkar), JSON'u biçimlendir / tek satıra indir
  (anahtar sırası korunur), ⌘↵ uygular, Esc kapatır. Sorgu sonuçlarında ve anahtarsız
  tablolarda salt okunur açılır.
- **Metin kutularında yatay kaydırma:** uzun değerde imleç hep görünür kalır; fareyle
  sürükleyerek seçerken kenarı geçince metin o yöne kayar (fare dışarıda durdukça
  devam eder, uzaklaştıkça hızlanır). SQL editörü ve büyük düzenleyicide aynısı dikeyde
  ve yatayda.
- **Sorgu iptali:** SQL sekmesinde çalışan sorgu "Durdur" düğmesi ya da ⌘. ile durur;
  geçen süre canlı sayılır. Postgres'te iptal isteği (TLS dahil), MySQL'de ikinci bir
  bağlantıdan `KILL QUERY`, SQLite'ta interrupt. Bağlantı açık kalır, hemen yeniden
  kullanılabilir.
- **Otomatik tamamlama (SQL editörü):** yazarken anahtar sözcük, tablo, sütun ve şema
  önerir. `FROM`/`JOIN` sonrasında önce tablolar; başka yerde önce ifadedeki tabloların
  sütunları. Takma adları tanır (`FROM orders o` → `o.`), `şema.` yazınca o şemanın
  tabloları. ↑↓ seç, ↵/⇥ ekle, Esc kapat, ⌃Space elle aç. Gerekirse adı tırnaklar.
  Adlar sekme açılınca bir kez yüklenir, CREATE/ALTER/DROP sonrası tazelenir.
- **Seçim, kopyalama, dışa aktarma:** grid'de oklarla gezinme, ⇧+ok / ⇧+tık ile aralık,
  satır numarasıyla tüm satır, ⌘A. ⌘C seçimi TSV olarak (tablolama programlarına
  yapıştırılır), ⇧⌘C başlıklarla kopyalar. Sağ tık menüsü: CSV / JSON / Markdown / SQL
  INSERT olarak kopyala, tüm sonucu CSV / JSON / SQL dosyasına kaydet, NULL yap, sil.
- **Menü çubuğu ve kısayollar:** Dosya / Görünüm / Pencere menüleri. ⌘N yeni bağlantı,
  ⌘T yeni SQL editörü (görünen sekmenin ya da ağaçta seçili bağlantının), ⌘W sekmeyi
  kapat, ⌘1…⌘9 sekmeye git, ⌃⇥ / ⌃⇧⇥ ya da ⇧⌘] / ⇧⌘[ sonraki/önceki sekme, ⌘R yenile
  (SQL sekmesinde çalıştır), ⌘F filtreye git, ⌘B kenar çubuğu, ⌘M küçült, ⌘Q çık.
  Kaydedilmemiş değişikliği olan sekme kapatılırken sorar.
- **Sorgu geçmişi ve oturum:** her çalıştırma (süre, sonuç, hata) bağlantıya göre
  `history.jsonl`'e yazılır; SQL sekmesinde "Geçmiş" / ⌘Y aranabilir paneli açar, tıklanan
  sorgu editöre gelir. Açık sekmeler (SQL metniyle), görünen sekme, kenar çubuğu ve pencere
  boyutu iki saniyede bir ve çıkışta `session.json`'a kaydedilir, açılışta geri gelir.
  Bağlantıların kalıcı kimliği (`uid`) var; ad değişse de geçmiş ve sekmeler bağlı kalır.
- **SSH tüneli (Postgres, MySQL):** bağlantı formunda "SSH tüneli üzerinden bağlan".
  Tüneli sistemdeki `ssh` açar (`-N -L`), bu yüzden `~/.ssh/config` takma adları,
  `ProxyJump`, ssh-agent ve anahtarlar çalışır. Tünel bağlantıyla yaşar: bağlantı kapanınca
  `ssh` da kapanır; koparsa havuz tüneli de yeniden açar. Sorgu iptali tünelden geçer.
- **Ağaçta yenileme ve arama:** başlıktaki yenile düğmesi (ya da bağlantının sağ tık
  menüsünde "Yenile") şemaları ve açık klasörleri yeniden yükler, açık dallar açık kalır.
  Arama kutusu yazdıkça tablo/view/index/trigger adlarını süzer; açık bağlantılarda
  Tables ve Views klasörleri gerekirse kendiliğinden yüklenir. Esc aramayı temizler.
- **Kaydırdıkça yükleme:** sonuçlar 10.000'lik partilerle gelir; sona 200 satır kala sonraki
  parti arka planda aynı sorgunun `LIMIT/OFFSET`'li haliyle getirilip eklenir (tablo ve
  SQL sekmesi). Sorguda zaten LIMIT varsa alt sorguya sarılır.
- **Tablo DDL'i:** tablo sekmesinde "Veri | DDL" anahtarı. DDL salt okunur, renkli bir
  editörde; "Kopyala" ve "Yenile". SQLite ve MySQL'de veritabanının kendi tanımı, Postgres'te
  katalogdan kurulur (sütunlar, varsayılan/identity/üretilmiş sütunlar, kısıtlar, ayrı
  index'ler, yorumlar); görünümler için `CREATE VIEW`.
- **Script modu:** "Tümünü çalıştır" (⇧⌘↵) editördeki ya da seçili tüm ifadeleri sırayla
  çalıştırır; her ifadenin sonucu ayrı bir sonuç sekmesinde (üzerine gelince SQL'i görünür),
  hata ya da durdurma script'i keser. Bölme, yorumların, metinlerin ve Postgres `$$`
  gövdelerinin içindeki `;`'leri dikkate almaz.
- **Kendiliğinden yenilenen ağaç:** SQL sekmesinde CREATE / ALTER / DROP çalışınca ağaç ve
  tamamlama listesi yenilenir; açık tablolar ve seçim korunur. Açık işlemde Commit beklenir.
- **⌘P arama kutusu:** açık bağlantıların tabloları ve görünümleri, açık sekmeler ve
  komutlar. Harfleri sırayla yazmak yeter (`ordit` → `order_items`), bağlantı ya da ortam adı
  da eklenebilir (`orders prod`). `>` yalnızca komutları gösterir. Kapalı bağlantılara
  kendiliğinden bağlanmaz. (`palette.rs`)
- **Editör kısayolları:** ⌘/ yorum, Tab / ⇧Tab seçili satırları içeri/dışarı, ⌥← / ⌥→ kelime
  kelime (⇧ ile seçer), ⌥⌫ kelime sil. Bul ve değiştir (⌘F, ⌘G, ⇧⌘G) bütün editörlerde;
  büyük/küçük harf ayırmaz. (`text_edit.rs`)
- **`.sql` dosyaları:** ⌘O aç, ⌘S kaydet, ⇧⌘S farklı kaydet. Yazılmamış değişiklik sekmede
  nokta ile görünür, kapatırken sorulur. Dosya dışarıda değiştiyse üzerine yazmadan önce
  sorulur; `\r\n` ve BOM korunur. En fazla 5 MB, UTF-8. (`sql_file.rs`)
- **Yabancı anahtardan satıra gitme:** hücre seçiliyken ⌘↵, alttaki düğme ya da sağ tık
  menüsü hedef tabloyu o satıra süzülmüş açar; çok sütunlu anahtarlarda da çalışır.
- **İpuçları:** ağaçta kesilen uzun adların tamamı üzerine gelince görünür.
- **İşlem kontrolü:** her SQL sekmesinin kendi oturumu vardır. "Otomatik commit"
  kapatılınca ilk ifadede işlem açılır, araç çubuğunda "İşlem açık · N ifade", Commit ve
  Rollback. Editöre yazılan `BEGIN` / `COMMIT` / `ROLLBACK` da aynı yoldan gider. Açık
  işlemli sekme kapatılırken sorulur; kapanınca işlem geri alınır. Bağlantı koparsa
  ifade işlem dışında tekrar denenmez.
- **Arayüz ayrıntıları:** kenar çubuğu genişliği ve SQL sekmesindeki editör/sonuç oranı
  sürüklenerek değişir (genişlik oturumda saklanır). Editörde çok satırlı `/* */` yorumları
  renklenir, uzun satırlarda altta yatay konum çubuğu görünür. Bağlantı penceresinde Enter
  kaydeder, Esc kapatır, Tab/⇧Tab alanlar arasında gezer. Tüm metin kutularında ⌘Z / ⇧⌘Z.
  Bağlantı satırında gecikme rozeti (`<1 ms`, `12 ms`).
- **Ağaçta daha fazla nesne:** tablo yapısında Constraints bölümü (CHECK, UNIQUE, EXCLUDE) ve
  sütunların varsayılan değerleri. Postgres'te Sequences, Functions, Data Types (enum,
  domain, bileşik) klasörleri; MySQL'de Functions (fonksiyon ve prosedürler). Görünümler
  çift tıkla veri sekmesinde açılır; fonksiyon, sequence, tip, index ve trigger'a çift
  tıklayınca tanımı (CREATE ...) yeni bir SQL sekmesinde açılır.
- **Tamamlama eklemeleri:** sık SQL fonksiyonları (`count(`, `coalesce(`...), alt sorgu ve
  CTE takma adları (`FROM (SELECT ...) s` → `s.`), CTE adları tablo gibi; `SELECT *`
  sonrası ⌃Space yıldızı ifadedeki tabloların sütun listesine açar.
- **BLOB ve tarih:** ikili hücreye çift tık (ya da ⇧↵) görüntüleyiciyi açar: boyut, hex
  dökümü, PNG/JPEG/GIF/WebP ise görselin kendisi, "Dosyaya kaydet…". Düzenlenebilir
  tablolarda tarih/zaman sütunları takvimli düzenleyicide açılır (güne tıklamak tarihi
  değiştirir, saat kalır; "Bugün", "Şimdi").
- **Sertifikalar (Postgres, MySQL):** bağlantı formunda "Sertifikalar": kendi CA'sı (PEM) ile
  sunucu doğrulama, istemci sertifikası (PKCS#12 .p12) ile mTLS; sertifika şifresi Keychain'de.
- **Paket ve imza:** `scripts/bundle.sh` release derlemesinden `target/bundle/Relink.app`'i
  kurar (ikon `packaging/icon.svg`'den, Info.plist, `dev.relink.app`). Sabit bir kimlikle
  imzalar: `RELINK_SIGN_IDENTITY` (ör. Developer ID) ya da bir kez
  `scripts/create-signing-identity.sh` ile oluşturulan "relink Local Signing"; yoksa ad-hoc.
  Sabit imza sayesinde Keychain izni her derlemede yeniden sorulmaz.
- **Ortam etiketi:** bağlantıya DEV / TEST / STAGING / PROD etiketi verilir; ağaçta,
  SQL araç çubuğunda rozet, sekmenin üstünde renkli şerit olarak görünür. Prod'da veriyi
  değiştiren ifadeler ve tablo kayıtları kırmızı bir onay çubuğu bekler. "Salt okunur"
  bağlantıda bu ifadeler çalıştırılmaz, tablo düzenleme kapalıdır ve oturumun kendisi de
  salt okunurdur (PG `default_transaction_read_only`, MySQL `READ ONLY`, SQLite read-only).
- **Ayarlar (⌘, / kenar çubuğundaki dişli):** arayüz, editör ve grid yazı boyutu, satır
  partisi, yeni sekmelerde otomatik commit, prod onayı, açılışta sekmeleri geri yükleme.
  Hemen uygulanır, `settings.json`'a yazılır.
- **Karşılama ekranı:** hiç sekme açık değilken ortada logo, Yeni bağlantı ve Ayarlar.
  Hiç bağlantı yokken (ilk açılış) kenar çubuğu gizlenir. Uygulama artık örnek
  bağlantılarla başlamıyor.
- **Tablo yüklenirken Durdur:** uzun süren tablo yüklemesi de iptal edilebilir.
- **Veri grid'i:** `uniform_list` ile virtualize edilmiş. Kaydırma çubukları, sütun
  genişletme, hücre seçimi ve Cmd+C ile kopyalama var.
- **SQL editörü:** satır numaraları, SQL vurgulama, ⌘↵ ile seçimi ya da imleçteki
  ifadeyi çalıştırma. Sonuç ya satırlar, ya etkilenen satır sayısı, ya da hata olarak
  geliyor. Geri al / yinele (⌘Z / ⇧⌘Z): art arda yazılan harfler tek adımda geri alınır.
- **Arayüz:** kendi yazdığımız text input (IME ve şifre modu dahil), dialog ve tema
  (`theme.rs`).

## Hedef

DBeaver'ın **yerini tutmak**, ama onun hantallığı olmadan. Her yeni özellik şu sorudan
geçer: *"DBeaver'da bunu her gün kullanıyor muyum?"* Evetse yapılır, sade tutulur;
hayırsa sona bırakılır ya da hiç yapılmaz.

## Kalanlar

### Faz 1 — DBeaver'ı bırakabilmek için şart olanlar
Hepsi tamamlandı (yukarıda "Hazır olanlar").

### Faz 2 — İyileştirmeler
Hepsi tamamlandı (yukarıda "Hazır olanlar").

### Bilinçli olarak yapmayacaklarımız (en azından şimdilik)
Bunlar DBeaver'ı ağırlaştıran, günlük işte nadiren kullanılan şeyler:
- Eklenti (plugin) sistemi.
- ER diyagramı **editörü** (ileride en fazla salt-okunur bir ilişki görünümü).
- Veri / şema karşılaştırma ve senkronizasyon sihirbazları.
- Görev zamanlayıcı, veri üreteci (mock data), raporlama.
- Onlarca veritabanı sürücüsü: SQLite, PostgreSQL, MySQL ve SQL Server'a odaklanıyoruz.
- Excel / PDF gibi ağır dışa aktarım biçimleri (CSV ve JSON yeterli).
- LICENSE dosyası: şimdilik eklenmiyor (karar verildi; tüm haklar saklı).

## Bilinen sorunlar

- SQL Server: Windows hesabı (NTLM) Active Directory'ye doğrulatıldı ama Windows'ta çalışan bir
  SQL Server'da denenmedi; Linux'taki SQL Server NTLM kabul etmez, orada "Bu oturum"
  (Kerberos) gerekir. Azure gerçek hesapla denenmedi (yönlendirme sahte sunucuyla sınandı).
- SSH tünelinde şifreyle giriş yok (anahtar / agent gerekir). Tünel üzerinden "Doğrula"
  SSL modu, sertifika 127.0.0.1 için olmadığından başarısız olur.
- MySQL'de `SLEEP()` durdurulunca hata vermez, `1` döndürür; sonuç yine gösterilir.
- MySQL'de satır sınırına ulaşan çok büyük bir sorguda, kalan satırlar sunucudan okunup
  atılır; bu birkaç saniye sürebilir.
- Her SQL sekmesinin kendi oturumu var, ama ağaç ve tablo sekmeleri bağlantı başına tek
  oturumu paylaşıyor: büyük bir tablo yüklenirken klasör açmak bekler.
- Postgres'te tanınmayan tipler (`int4range`, diziler...) `<tip_adı>` olarak gösteriliyor.
- `cargo run` ile çalışan imzasız geliştirme sürümünde macOS, yeniden derlemeden sonra
  Keychain iznini tekrar sorabilir; `scripts/bundle.sh` ile imzalanan paket sormaz.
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

SQL Server 2022 (`relink-mssql-test`, port 51433, kullanıcı `sa`, şifre `Relink-test1`,
veritabanı `relink`; `docker start relink-mssql-test`).

MySQL 8 (port 53306, kullanıcı `root`, şifre `relink-test`, kendinden imzalı SSL ile):

```bash
docker run -d --name relink-mysql-test -e MYSQL_ROOT_PASSWORD=relink-test \
  -e MYSQL_DATABASE=relink -p 53306:3306 mysql:8.0
```

Not: `docker exec ... mysql` ile Türkçe veri eklerken `--default-character-set=utf8mb4`
verin; yoksa istemci latin1 kullanır ve harfler bozuk kaydedilir.

Kaldırmak için:

```bash
docker rm -f relink-pg-test relink-pg-ssl relink-mysql-test
```
