//! Bounded TTL cache with per-key single-flight loading (Guava `LoadingCache` equivalent:
//! `expireAfterWrite` + `maximumSize`; failures are not cached).

use std::collections::HashMap;
use std::future::Future;
use std::hash::Hash;
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;

/// Mod constant `AbstractSkinProvider.MAX_CACHE_SIZE`.
pub const MAX_CACHE_SIZE: usize = 1000;

pub struct TtlCache<K, V> {
    ttl: Duration,
    max: usize,
    entries: Mutex<HashMap<K, (Instant, V)>>,
    flights: Mutex<HashMap<K, Arc<tokio::sync::Mutex<()>>>>,
}

impl<K: Hash + Eq + Clone, V: Clone> TtlCache<K, V> {
    /// A zero `ttl` disables caching (every call loads).
    pub fn new(ttl: Duration, max: usize) -> Self {
        Self { ttl, max: max.max(1), entries: Mutex::new(HashMap::new()), flights: Mutex::new(HashMap::new()) }
    }

    pub fn get(&self, key: &K) -> Option<V> {
        if self.ttl.is_zero() {
            return None;
        }
        let mut map = self.entries.lock();
        match map.get(key) {
            Some((at, v)) if at.elapsed() < self.ttl => Some(v.clone()),
            Some(_) => {
                map.remove(key);
                None
            }
            None => None,
        }
    }

    pub fn insert(&self, key: K, value: V) {
        if self.ttl.is_zero() {
            return;
        }
        let mut map = self.entries.lock();
        if map.len() >= self.max && !map.contains_key(&key) {
            let ttl = self.ttl;
            map.retain(|_, (at, _)| at.elapsed() < ttl);
            if map.len() >= self.max
                && let Some(oldest) = map.iter().min_by_key(|(_, (at, _))| *at).map(|(k, _)| k.clone())
            {
                map.remove(&oldest);
            }
        }
        map.insert(key, (Instant::now(), value));
    }

    pub fn len(&self) -> usize {
        self.entries.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Return the cached value or run `load` once per key at a time; only `Ok` is cached.
    pub async fn get_or_load<E, F, Fut>(&self, key: K, load: F) -> Result<V, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<V, E>>,
    {
        if let Some(v) = self.get(&key) {
            return Ok(v);
        }
        let flight = self.flights.lock().entry(key.clone()).or_default().clone();
        let _guard = flight.lock().await;
        let result = match self.get(&key) {
            Some(v) => Ok(v),
            None => match load().await {
                Ok(v) => {
                    self.insert(key.clone(), v.clone());
                    Ok(v)
                }
                Err(e) => Err(e),
            },
        };
        drop(_guard);
        // Last waiter removes the flight entry (the map holds one reference, we hold one).
        let mut flights = self.flights.lock();
        if Arc::strong_count(&flight) <= 2 {
            flights.remove(&key);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn caches_successes_only() {
        let cache: TtlCache<String, u32> = TtlCache::new(Duration::from_secs(60), 10);
        let calls = AtomicUsize::new(0);
        let r: Result<u32, String> = cache
            .get_or_load("a".into(), || async {
                calls.fetch_add(1, Ordering::SeqCst);
                Err("boom".to_string())
            })
            .await;
        assert!(r.is_err());
        assert!(cache.is_empty());
        for _ in 0..3 {
            let v: Result<u32, String> = cache
                .get_or_load("a".into(), || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(7)
                })
                .await;
            assert_eq!(v.unwrap(), 7);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn zero_ttl_never_caches() {
        let cache: TtlCache<u8, u8> = TtlCache::new(Duration::ZERO, 10);
        let calls = AtomicUsize::new(0);
        for _ in 0..3 {
            let _: Result<u8, ()> = cache
                .get_or_load(1, || async {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Ok(1)
                })
                .await;
        }
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(cache.is_empty());
    }

    #[tokio::test]
    async fn entries_expire() {
        let cache: TtlCache<u8, u8> = TtlCache::new(Duration::from_millis(30), 10);
        cache.insert(1, 1);
        assert_eq!(cache.get(&1), Some(1));
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(cache.get(&1), None);
    }

    #[tokio::test]
    async fn bounded_size_evicts_oldest() {
        let cache: TtlCache<u32, u32> = TtlCache::new(Duration::from_secs(60), 3);
        for i in 0..6 {
            cache.insert(i, i);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&5), Some(5));
        assert_eq!(cache.get(&0), None);
    }

    #[tokio::test]
    async fn concurrent_loads_are_single_flight() {
        let cache = Arc::new(TtlCache::<u8, u8>::new(Duration::from_secs(60), 10));
        let calls = Arc::new(AtomicUsize::new(0));
        let mut tasks = Vec::new();
        for _ in 0..10 {
            let (cache, calls) = (cache.clone(), calls.clone());
            tasks.push(tokio::spawn(async move {
                cache
                    .get_or_load(1, || async {
                        calls.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(30)).await;
                        Ok::<_, ()>(9)
                    })
                    .await
                    .unwrap()
            }));
        }
        for t in tasks {
            assert_eq!(t.await.unwrap(), 9);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(cache.flights.lock().is_empty());
    }
}
