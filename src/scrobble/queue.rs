//! Fila offline de scrobbles, uma por serviço, persistida em `data_dir()/scrobbles.json`.
//! Envia sempre dos mais antigos para os mais novos; em falha de rede espera cada vez mais
//! (30 s, 1 min, 2 min… até 1 h) antes de tentar de novo.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::Scrobble;
use crate::{fsutil, paths};

/// Acima disso, os mais antigos são descartados (ninguém vai reconectar meses depois).
pub const MAX_PENDING: usize = 5_000;
const BACKOFF_START: Duration = Duration::from_secs(30);
const BACKOFF_MAX: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Service {
    ListenBrainz,
    LastFm,
}

impl Service {
    pub const ALL: [Service; 2] = [Service::ListenBrainz, Service::LastFm];

    pub fn name(self) -> &'static str {
        match self {
            Service::ListenBrainz => "ListenBrainz",
            Service::LastFm => "Last.fm",
        }
    }

    fn slot(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Pending {
    listenbrainz: Vec<Scrobble>,
    lastfm: Vec<Scrobble>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Retry {
    attempts: u32,
    not_before: Option<Instant>,
}

#[derive(Debug)]
pub struct ScrobbleQueue {
    path: PathBuf,
    pending: Pending,
    retry: [Retry; 2],
}

impl Default for ScrobbleQueue {
    fn default() -> Self {
        Self::load_from(paths::data_dir().join("scrobbles.json"))
    }
}

impl ScrobbleQueue {
    pub fn load_from(path: PathBuf) -> Self {
        // Ilegível: a fila pendente é guardada ao lado em vez de sumir na próxima gravação.
        let (pending, _) = fsutil::load_json_or_default(&path);
        Self { path, pending, retry: Default::default() }
    }

    /// Grava na thread escritora do app (a versão mais recente vence).
    pub fn save(&self) {
        let pending = self.pending.clone();
        fsutil::save_latest(self.path.clone(), move || {
            serde_json::to_vec(&pending).map_err(|err| log::error!("scrobble: falha ao serializar a fila: {err}")).ok()
        });
    }

    fn list(&self, s: Service) -> &Vec<Scrobble> {
        match s {
            Service::ListenBrainz => &self.pending.listenbrainz,
            Service::LastFm => &self.pending.lastfm,
        }
    }

    fn list_mut(&mut self, s: Service) -> &mut Vec<Scrobble> {
        match s {
            Service::ListenBrainz => &mut self.pending.listenbrainz,
            Service::LastFm => &mut self.pending.lastfm,
        }
    }

    pub fn len(&self, s: Service) -> usize {
        self.list(s).len()
    }

    pub fn total(&self) -> usize {
        Service::ALL.iter().map(|&s| self.len(s)).sum()
    }

    pub fn push(&mut self, s: Service, item: Scrobble) {
        let list = self.list_mut(s);
        if list.contains(&item) {
            return;
        }
        list.push(item);
        let excess = list.len().saturating_sub(MAX_PENDING);
        list.drain(..excess);
    }

    /// Próximo lote a enviar (os mais antigos).
    pub fn batch(&self, s: Service, max: usize) -> Vec<Scrobble> {
        self.list(s).iter().take(max).cloned().collect()
    }

    /// Tira da fila os itens enviados (ou descartados) e zera a espera.
    pub fn ack(&mut self, s: Service, done: &[Scrobble]) {
        self.list_mut(s).retain(|x| !done.contains(x));
        self.retry[s.slot()] = Retry::default();
    }

    /// Falha passageira: agenda a próxima tentativa e devolve quanto esperar.
    pub fn failed(&mut self, s: Service, now: Instant) -> Duration {
        let r = &mut self.retry[s.slot()];
        let delay = BACKOFF_START.saturating_mul(1u32 << r.attempts.min(16)).min(BACKOFF_MAX);
        r.attempts = r.attempts.saturating_add(1);
        r.not_before = Some(now + delay);
        delay
    }

    /// Pode tentar enviar agora (sem espera pendente).
    pub fn ready(&self, s: Service, now: Instant) -> bool {
        self.retry[s.slot()].not_before.is_none_or(|t| now >= t)
    }

    /// "Enviar agora": esquece as esperas.
    pub fn reset_backoff(&mut self) {
        self.retry = Default::default();
    }

    /// Remove itens com `listened_at` anterior a `cutoff`; devolve quantos saíram.
    pub fn prune_older_than(&mut self, s: Service, cutoff: u64) -> usize {
        let list = self.list_mut(s);
        let before = list.len();
        list.retain(|x| x.listened_at >= cutoff);
        before - list.len()
    }

    pub fn clear(&mut self, s: Service) {
        self.list_mut(s).clear();
        self.retry[s.slot()] = Retry::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scrobble::TrackInfo;
    use std::fs;

    fn item(n: u64) -> Scrobble {
        Scrobble {
            track: TrackInfo {
                artist: "A".into(),
                title: format!("T{n}"),
                album: String::new(),
                album_artist: String::new(),
                duration_ms: 200_000,
                track_no: None,
            },
            listened_at: 1_000 + n,
        }
    }

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aurora-scrobble-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let f = dir.join("scrobbles.json");
        let _ = fs::remove_file(&f);
        f
    }

    #[test]
    fn persists_per_service_in_order() {
        let path = temp_file("persist");
        let mut q = ScrobbleQueue::load_from(path.clone());
        for n in 0..3 {
            q.push(Service::ListenBrainz, item(n));
        }
        q.push(Service::LastFm, item(9));
        q.push(Service::LastFm, item(9)); // duplicado é ignorado
        q.save();
        fsutil::flush();

        let back = ScrobbleQueue::load_from(path);
        assert_eq!(back.batch(Service::ListenBrainz, 10), vec![item(0), item(1), item(2)]);
        assert_eq!(back.batch(Service::LastFm, 10), vec![item(9)]);
        assert_eq!(back.total(), 4);
    }

    #[test]
    fn corrupt_or_missing_file_is_empty() {
        let path = temp_file("corrupt");
        assert_eq!(ScrobbleQueue::load_from(path.clone()).total(), 0);
        fs::write(&path, b"{nope").unwrap();
        assert_eq!(ScrobbleQueue::load_from(path.clone()).total(), 0);
        assert!(!path.exists(), "o arquivo ilegível é guardado ao lado, não sobrescrito");
    }

    #[test]
    fn retry_keeps_order_and_ack_removes_only_sent() {
        let mut q = ScrobbleQueue::load_from(temp_file("retry"));
        let s = Service::LastFm;
        for n in 0..5 {
            q.push(s, item(n));
        }
        let first = q.batch(s, 2);
        assert_eq!(first, vec![item(0), item(1)]);

        // Falha de rede: o mesmo lote volta primeiro na próxima tentativa.
        let t0 = Instant::now();
        assert_eq!(q.failed(s, t0), Duration::from_secs(30));
        assert!(!q.ready(s, t0 + Duration::from_secs(10)));
        assert!(q.ready(s, t0 + Duration::from_secs(30)));
        assert!(q.ready(Service::ListenBrainz, t0), "a espera é por serviço");
        assert_eq!(q.batch(s, 2), first);

        // Chegou outro enquanto enviava; o ack só remove o que foi enviado.
        q.push(s, item(5));
        q.ack(s, &first);
        assert_eq!(q.batch(s, 10), vec![item(2), item(3), item(4), item(5)]);
        assert!(q.ready(s, t0));
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let mut q = ScrobbleQueue::load_from(temp_file("backoff"));
        let now = Instant::now();
        let delays: Vec<u64> = (0..10).map(|_| q.failed(Service::ListenBrainz, now).as_secs()).collect();
        assert_eq!(&delays[..4], &[30, 60, 120, 240]);
        assert_eq!(*delays.last().unwrap(), 3600);
        q.reset_backoff();
        assert!(q.ready(Service::ListenBrainz, now));
        assert_eq!(q.failed(Service::ListenBrainz, now).as_secs(), 30);
    }

    #[test]
    fn caps_size_and_prunes_old() {
        let mut q = ScrobbleQueue::load_from(temp_file("cap"));
        for n in 0..(MAX_PENDING as u64 + 10) {
            q.push(Service::ListenBrainz, item(n));
        }
        assert_eq!(q.len(Service::ListenBrainz), MAX_PENDING);
        assert_eq!(q.batch(Service::ListenBrainz, 1), vec![item(10)]);

        q.push(Service::LastFm, item(0));
        q.push(Service::LastFm, item(50));
        assert_eq!(q.prune_older_than(Service::LastFm, 1_010), 1);
        assert_eq!(q.batch(Service::LastFm, 5), vec![item(50)]);
        q.clear(Service::LastFm);
        assert_eq!(q.len(Service::LastFm), 0);
    }
}
