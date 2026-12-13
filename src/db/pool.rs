//! Açık bağlantıların havuzu: her bağlantı için bir sürücü, ilk kullanımda açılır ve
//! sonraki işlemlerde (klasör açmak, tablo açmak, sorgu çalıştırmak) yeniden kullanılır.
//!
//! Sürücüler bloklayan (senkron) çalıştığı için havuz arka plan iş parçacıklarından
//! kullanılır. Aynı bağlantıyı aynı anda iki iş kullanmak isterse `Mutex` sırayla bekletir.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use gpui::{App, Global};

use super::{Canceler, DbDriver, DbError, connect};
use crate::connection::ConnectionConfig;

type SharedDriver = Arc<Mutex<Box<dyn DbDriver>>>;

/// Havuzdaki bir bağlantı: sürücü ve onun iptal tutamacı. Tutamaç ayrı durur, çünkü
/// sorgu çalışırken sürücünün kilidi tutuluyor.
#[derive(Clone)]
struct Entry {
    driver: SharedDriver,
    canceler: Option<Arc<dyn Canceler>>,
}

/// Uygulama genelinde tek bir tane bulunur (`cx.global::<Pool>()`). Klonlamak ucuzdur:
/// klonlar aynı havuzu paylaşır, bu yüzden arka plan görevlerine rahatça taşınabilir.
#[derive(Clone, Default)]
pub struct Pool {
    drivers: Arc<Mutex<HashMap<usize, Entry>>>,
}

impl Global for Pool {}

/// Bir iş parçacığı kilit tutarken çöktüyse (panic) Mutex "zehirlenir". Veri hâlâ
/// kullanılabilir durumda olduğu için kilidi yine de alıyoruz.
fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Pool {
    /// Uygulamanın havuzu. Henüz yoksa oluşturur (böylece kimse "önce kuruldu mu?"
    /// diye düşünmek zorunda kalmaz; `cx.global` olsaydı yokken programı durdururdu).
    pub fn global(cx: &mut App) -> Pool {
        if let Some(pool) = cx.try_global::<Pool>() {
            return pool.clone();
        }
        let pool = Pool::default();
        cx.set_global(pool.clone());
        pool
    }

    /// `id` bağlantısının sürücüsüyle `operation`'ı çalıştırır. Sürücü yoksa açar.
    /// Bağlantı kopmuşsa (sunucu yeniden başladı, ağ gitti...) bir kez yeniden bağlanıp
    /// tekrar dener.
    pub fn run<T>(
        &self,
        id: usize,
        config: &ConnectionConfig,
        operation: impl Fn(&mut dyn DbDriver) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let driver = self.driver(id, config)?;
        let (result, alive) = {
            let mut driver = lock(&driver);
            let result = operation(driver.as_mut());
            (result, driver.is_alive())
        };
        if result.is_err() && !alive {
            log::info!("bağlantı {id} kopmuş, yeniden bağlanılıyor");
            self.forget(id);
            let driver = self.driver(id, config)?;
            return operation(lock(&driver).as_mut());
        }
        result
    }

    /// `run` gibi, ama bağlantı koparsa yeniden bağlanıp tekrar DENEMEZ. Elle açılmış bir
    /// işlemde kullanılır: kopan bağlantıyla işlem de gitmiştir; ifadeyi yeni bağlantıda
    /// çalıştırmak onu işlemin dışında (kalıcı olarak) çalıştırmak olurdu.
    pub fn run_once<T>(
        &self,
        id: usize,
        config: &ConnectionConfig,
        operation: impl FnOnce(&mut dyn DbDriver) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let driver = self.driver(id, config)?;
        let (result, alive) = {
            let mut driver = lock(&driver);
            let result = operation(driver.as_mut());
            (result, driver.is_alive())
        };
        if result.is_err() && !alive {
            self.forget(id);
            return Err(DbError(
                "Bağlantı koptu; açık işlem geri alındı (hiçbir şey kaydedilmedi).".into(),
            ));
        }
        result
    }

    /// `id` bağlantısında çalışan sorguyu durdurur. Bağlantı henüz açılmadıysa yapacak
    /// bir şey yoktur. Sorgu, kendi iş parçacığında bir "iptal edildi" hatasıyla biter.
    pub fn cancel(&self, id: usize) -> Result<(), DbError> {
        let canceler = lock(&self.drivers)
            .get(&id)
            .and_then(|entry| entry.canceler.clone());
        match canceler {
            Some(canceler) => canceler.cancel(),
            None => Ok(()),
        }
    }

    /// Bağlantıyı kapatır (ayarları değişti ya da silindi). Bir sonraki işlem yeniden açar.
    pub fn forget(&self, id: usize) {
        lock(&self.drivers).remove(&id);
    }

    fn driver(&self, id: usize, config: &ConnectionConfig) -> Result<SharedDriver, DbError> {
        if let Some(entry) = lock(&self.drivers).get(&id) {
            return Ok(entry.driver.clone());
        }
        // Bağlanmak zaman alabilir: bu sırada havuzu kilitli tutmayalım ki diğer
        // bağlantıların işleri beklemesin.
        let driver = connect(config)?;
        let entry = Entry {
            canceler: driver.canceler(),
            driver: Arc::new(Mutex::new(driver)),
        };
        // Bu arada başka bir iş aynı bağlantıyı açmış olabilir; varsa onu kullan.
        Ok(lock(&self.drivers)
            .entry(id)
            .or_insert(entry)
            .driver
            .clone())
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        lock(&self.drivers).len()
    }
}
